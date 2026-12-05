use crate::checker::{check_snapshot, diff_snapshots};
use crate::chip_cfg::{
    default_chip_config, evaluate_clock, find_pins_for_signal, resolve_chip_spec,
    solve_clock_for_target,
};
use crate::codegen::{generate_c_header, generate_rust_init};
use crate::eco::plan_eco;
use crate::error::Result;
use crate::flash::{plan_flash, FlashOptions};
use crate::loader::load_snapshot;
use crate::monitor::{
    build_bench_evidence, compress_serial_lines, list_serial_port_details, sample_serial_session,
    BenchEvidence, ResetStrategy,
};
use crate::pack::build_board_pack;
use crate::size::{
    diff_memory_reports, inspect_elf_memory, inspect_or_load_report, MemoryBudget, SymbolResolver,
};
use clap::ValueEnum;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;

/// Permission tier governing what operations the RavomIO MCP server may execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum McpMode {
    /// Inspect, check, diff, chip query, ELF sizing, and dry-run codegen preview only.
    ReadOnly,
    /// Allow build / file-writing tools in addition to read-only tools.
    Build,
    /// Allow hardware-mutating tools (flash / serial control) in addition to build tools.
    Hardware,
}

impl McpMode {
    /// Stable lowercase identifier exposed in MCP `initialize` metadata.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Build => "build",
            Self::Hardware => "hardware",
        }
    }
}

fn serialize_payload<T: serde::Serialize>(
    value: &T,
    compact: bool,
) -> std::result::Result<String, String> {
    if compact {
        serde_json::to_string(value).map_err(|e| e.to_string())
    } else {
        serde_json::to_string_pretty(value).map_err(|e| e.to_string())
    }
}

/// Handle a single JSON-RPC 2.0 MCP request and return an optional response payload.
pub fn handle_request(req: &Value, mode: McpMode, compact: bool) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "ravomio",
                "version": env!("CARGO_PKG_VERSION"),
                "mode": mode.as_str(),
                "compact": compact
            }
        })),
        "notifications/initialized" => return None,
        "tools/list" => Ok(json!({
            "tools": [
                {
                    "name": "eda_inspect",
                    "description": "Inspect MCU metadata and pin connections from a schematic snapshot.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    }
                },
                {
                    "name": "eda_check",
                    "description": "Run static MCU pin-conflict, SWD, and SYSCLK checks before PCB fabrication.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    }
                },
                {
                    "name": "eda_diff",
                    "description": "Diff two schematic revisions to pinpoint remapped, added, or removed MCU pins.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "before": { "type": "string" },
                            "after": { "type": "string" }
                        },
                        "required": ["before", "after"]
                    }
                },
                {
                    "name": "eda_codegen",
                    "description": "Preview C (board_pins.h) and Rust (board_init.rs) pin bindings; blocked when eda_check reports errors unless force=true.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "force": { "type": "boolean" }
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "eda_chip_info",
                    "description": "Query MCU package pinout provenance, candidate pins for a peripheral signal, and solved clock tree.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "mcu": { "type": "string" },
                            "family": { "type": "string" },
                            "signal": { "type": "string" },
                            "target_mhz": { "type": "integer" }
                        },
                        "required": ["mcu"]
                    }
                },
                {
                    "name": "elf_size",
                    "description": "Analyze firmware ELF Flash/RAM/Stack footprint, top symbols, PT_LOAD segments, optional baseline diff, and memory budget gates.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "diff_against": { "type": "string" },
                            "symbols": { "type": "integer" },
                            "max_flash_bytes": { "type": "integer" },
                            "max_ram_bytes": { "type": "integer" },
                            "min_stack_bytes": { "type": "integer" },
                            "max_symbol_bytes": { "type": "integer" }
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "device_list",
                    "description": "List detected host USB/serial devices.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {}
                    }
                },
                {
                    "name": "flash_plan",
                    "description": "Dry-run plan a safe probe-rs/espflash write or read-only SPI backup command without mutating hardware.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "mcu": { "type": "string" },
                            "artifact": { "type": "string" },
                            "port": { "type": "string" },
                            "baud": { "type": "integer" },
                            "offset": { "type": "string" },
                            "backup_to": { "type": "string" }
                        },
                        "required": ["mcu", "artifact"]
                    }
                },
                {
                    "name": "monitor_sample",
                    "description": "[hardware mode only] Sample serial output with optional safe reset, commands, ELF backtrace decoding, and structured bench evidence.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "port": { "type": "string" },
                            "baud": { "type": "integer" },
                            "mcu": { "type": "string" },
                            "elf": { "type": "string" },
                            "reset": { "type": "string" },
                            "duration_ms": { "type": "integer" },
                            "commands": { "type": "array", "items": { "type": "string" } },
                            "until": { "type": "string" }
                        },
                        "required": ["port"]
                    }
                },
                {
                    "name": "eda_eco_plan",
                    "description": "Generate an auditable Rev A -> Rev B Hardware ECO plan from a schematic snapshot, optional bench evidence.json, and optional ELF report.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "evidence": { "type": "string" },
                            "elf": { "type": "string" },
                            "flash_capacity": { "type": "integer" }
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "eda_pack_board",
                    "description": "Preview an AI-Ready Board Pack (BOARD_AI.md, SKILL.md, C/Rust BSP, platformio.ini, board_pack.json); blocked on check errors unless force=true.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "evidence": { "type": "string" },
                            "elf": { "type": "string" },
                            "force": { "type": "boolean" }
                        },
                        "required": ["path"]
                    }
                },
                {
                    "name": "log_compress",
                    "description": "Deduplicate noisy serial or compiler logs in rtk style while preserving errors/backtraces, returning compact lines and byte-saving stats.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "lines": { "type": "array", "items": { "type": "string" } }
                        }
                    }
                }
            ]
        })),
        "tools/call" => dispatch_tool_call(req.get("params"), mode, compact),
        other => Err(format!("unsupported method: {other}")),
    };

    let response = match result {
        Ok(val) => json!({ "jsonrpc": "2.0", "id": id, "result": val }),
        Err(msg) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32602, "message": msg }
        }),
    };
    Some(response)
}

fn dispatch_tool_call(
    params: Option<&Value>,
    mode: McpMode,
    compact: bool,
) -> std::result::Result<Value, String> {
    let params = params.ok_or_else(|| "missing params".to_string())?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing tool name".to_string())?;
    let args = params.get("arguments").unwrap_or(&Value::Null);

    let payload = match name {
        "eda_inspect" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            serialize_payload(&snap, compact)?
        }
        "eda_check" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let report = check_snapshot(&snap);
            serialize_payload(&report, compact)?
        }
        "eda_diff" => {
            let before = args
                .get("before")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `before`".to_string())?;
            let after = args
                .get("after")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `after`".to_string())?;
            let b = load_snapshot(Path::new(before)).map_err(|e| e.to_string())?;
            let a = load_snapshot(Path::new(after)).map_err(|e| e.to_string())?;
            let diff = diff_snapshots(&b, &a);
            serialize_payload(&diff, compact)?
        }
        "eda_codegen" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let check = check_snapshot(&snap);
            if !check.passed && !force {
                return Err(format!(
                    "guardrail blocked codegen: {} error(s) found (run `eda_check` first or pass force=true)",
                    check.errors
                ));
            }
            let bundle = json!({
                "check_passed": check.passed,
                "warnings": check.warnings,
                "board_pins.h": generate_c_header(&snap),
                "board_init.rs": generate_rust_init(&snap),
            });
            serialize_payload(&bundle, compact)?
        }
        "eda_chip_info" => {
            let mcu = args
                .get("mcu")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `mcu`".to_string())?;
            let family = args.get("family").and_then(Value::as_str);
            let signal = args.get("signal").and_then(Value::as_str);
            let target_mhz = args
                .get("target_mhz")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let spec = resolve_chip_spec(mcu, family);
            let candidates = signal.map(|s| find_pins_for_signal(&spec, s));
            let solved_cfg = match target_mhz {
                Some(mhz) => solve_clock_for_target(&spec.clock, spec.clock.default_hse_mhz, mhz),
                None => default_chip_config(&spec).clock,
            };
            let clock_report = evaluate_clock(&spec.clock, &solved_cfg);
            let info = json!({
                "mcu": spec.mcu,
                "core": spec.core,
                "package": spec.package,
                "provenance": spec.provenance.label(),
                "pin_count": spec.pins.len(),
                "max_sysclk_mhz": spec.clock.max_sysclk_mhz,
                "signal_candidates": candidates,
                "clock_report": clock_report,
            });
            serialize_payload(&info, compact)?
        }
        "elf_size" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let report = inspect_elf_memory(Path::new(path)).map_err(|e| e.to_string())?;
            let budget = MemoryBudget {
                max_flash_bytes: args.get("max_flash_bytes").and_then(Value::as_u64),
                max_ram_bytes: args.get("max_ram_bytes").and_then(Value::as_u64),
                min_stack_bytes: args.get("min_stack_bytes").and_then(Value::as_u64),
                max_symbol_bytes: args.get("max_symbol_bytes").and_then(Value::as_u64),
            };
            let budget_res = budget.validate(&report);
            let diff = if let Some(base) = args.get("diff_against").and_then(Value::as_str) {
                let before = inspect_or_load_report(Path::new(base)).map_err(|e| e.to_string())?;
                Some(diff_memory_reports(&before, &report))
            } else {
                None
            };
            let sym_limit = args
                .get("symbols")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(10);
            let top_symbols: Vec<_> = report.top_symbols(sym_limit).to_vec();
            let out = json!({
                "summary": report.summary_line(),
                "flash_bytes": report.flash_bytes,
                "ram_bytes": report.total_ram_bytes(),
                "stack_bytes": report.stack_bytes,
                "sections": report.sections,
                "segments": report.segments,
                "top_symbols": top_symbols,
                "diff": diff,
                "budget_passed": budget_res.is_ok(),
                "budget_error": budget_res.err().map(|e| e.to_string()),
            });
            serialize_payload(&out, compact)?
        }
        "device_list" => {
            let devices = list_serial_port_details();
            serialize_payload(&devices, compact)?
        }
        "flash_plan" => {
            let mcu = args
                .get("mcu")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `mcu`".to_string())?;
            let artifact = args
                .get("artifact")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `artifact`".to_string())?;
            let opts = FlashOptions {
                port: args.get("port").and_then(Value::as_str).map(str::to_string),
                baud: args
                    .get("baud")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                offset: args
                    .get("offset")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                backup_to: args
                    .get("backup_to")
                    .and_then(Value::as_str)
                    .map(std::path::PathBuf::from),
            };
            let plan = plan_flash(mcu, Path::new(artifact), &opts).map_err(|e| e.to_string())?;
            serialize_payload(&plan, compact)?
        }
        "monitor_sample" => {
            if mode != McpMode::Hardware {
                return Err(format!(
                    "permission denied: `monitor_sample` requires `--mode hardware` (current mode: `{}`)",
                    mode.as_str()
                ));
            }
            let port = args
                .get("port")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `port`".to_string())?;
            let baud = args
                .get("baud")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(115_200);
            let mcu = args.get("mcu").and_then(Value::as_str).map(str::to_string);
            let reset = match args.get("reset").and_then(Value::as_str) {
                Some(r) => Some(ResetStrategy::parse(r).map_err(|e| e.to_string())?),
                None => None,
            };
            let duration_ms = args
                .get("duration_ms")
                .and_then(Value::as_u64)
                .unwrap_or(1500);
            let commands: Vec<String> = args
                .get("commands")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let until = args.get("until").and_then(Value::as_str);
            let resolver = args
                .get("elf")
                .and_then(Value::as_str)
                .and_then(|p| SymbolResolver::from_elf(Path::new(p)).ok());

            let (lines, matched) =
                sample_serial_session(port, baud, reset, duration_ms, &commands, until)
                    .map_err(|e| e.to_string())?;
            let evidence =
                build_bench_evidence(port, baud, mcu, reset, lines, matched, resolver.as_ref());
            serialize_payload(&evidence, compact)?
        }
        "eda_eco_plan" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let ev_opt: Option<BenchEvidence> = match args.get("evidence").and_then(Value::as_str) {
                Some(p) => {
                    let raw = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                    Some(serde_json::from_str(&raw).map_err(|e| e.to_string())?)
                }
                None => None,
            };
            let elf_opt = match args.get("elf").and_then(Value::as_str) {
                Some(p) => Some(inspect_or_load_report(Path::new(p)).map_err(|e| e.to_string())?),
                None => None,
            };
            let cap = args.get("flash_capacity").and_then(Value::as_u64);
            let eco = plan_eco(&snap, ev_opt.as_ref(), elf_opt.as_ref(), cap);
            serialize_payload(&eco, compact)?
        }
        "eda_pack_board" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let ev_opt: Option<BenchEvidence> = match args.get("evidence").and_then(Value::as_str) {
                Some(p) => {
                    let raw = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
                    Some(serde_json::from_str(&raw).map_err(|e| e.to_string())?)
                }
                None => None,
            };
            let elf_opt = match args.get("elf").and_then(Value::as_str) {
                Some(p) => Some(inspect_or_load_report(Path::new(p)).map_err(|e| e.to_string())?),
                None => None,
            };
            let bundle = build_board_pack(&snap, ev_opt.as_ref(), elf_opt.as_ref())
                .map_err(|e| e.to_string())?;
            if !bundle.check_report.passed && !force {
                return Err(format!(
                    "guardrail blocked board pack: {} error(s) found (run `eda_check` first or pass force=true)",
                    bundle.check_report.errors
                ));
            }
            serialize_payload(&bundle, compact)?
        }
        "log_compress" => {
            let raw_lines: Vec<String> =
                if let Some(path) = args.get("path").and_then(Value::as_str) {
                    std::fs::read_to_string(path)
                        .map_err(|e| e.to_string())?
                        .lines()
                        .map(str::to_string)
                        .collect()
                } else if let Some(arr) = args.get("lines").and_then(Value::as_array) {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                } else {
                    return Err("provide either `path` or `lines`".to_string());
                };
            let (lines, stats) = compress_serial_lines(&raw_lines);
            serialize_payload(&json!({ "stats": stats, "lines": lines }), compact)?
        }
        other => return Err(format!("unknown tool: {other}")),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": payload }]
    }))
}

/// Run the stdio JSON-RPC 2.0 MCP server loop until EOF.
pub fn run_stdio_server(mode: McpMode, compact: bool) -> Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(err) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("parse error: {err}") }
                });
                writeln!(stdout, "{err_resp}")?;
                stdout.flush()?;
                continue;
            }
        };
        if let Some(resp) = handle_request(&req, mode, compact) {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_all_twelve_mcp_tools_and_queries_chip_info() {
        let resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list"
            }),
            McpMode::ReadOnly,
            true,
        )
        .expect("response");
        let tools = resp["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 12);
        assert!(tools.iter().any(|t| t["name"] == "eda_check"));
        assert!(tools.iter().any(|t| t["name"] == "eda_diff"));
        assert!(tools.iter().any(|t| t["name"] == "eda_chip_info"));
        assert!(tools.iter().any(|t| t["name"] == "elf_size"));
        assert!(tools.iter().any(|t| t["name"] == "device_list"));
        assert!(tools.iter().any(|t| t["name"] == "flash_plan"));
        assert!(tools.iter().any(|t| t["name"] == "monitor_sample"));
        assert!(tools.iter().any(|t| t["name"] == "eda_eco_plan"));
        assert!(tools.iter().any(|t| t["name"] == "eda_pack_board"));
        assert!(tools.iter().any(|t| t["name"] == "log_compress"));

        let chip_resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "eda_chip_info",
                    "arguments": {
                        "mcu": "STM32F103C8T6",
                        "signal": "USART1_TX",
                        "target_mhz": 72
                    }
                }
            }),
            McpMode::ReadOnly,
            true,
        )
        .expect("chip response");
        let text = chip_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("text payload");
        let parsed: Value = serde_json::from_str(text).expect("json payload");
        assert_eq!(parsed["provenance"], "Builtin Exact");
        assert_eq!(parsed["signal_candidates"], json!(["PA9"]));
    }

    #[test]
    fn eda_codegen_guardrail_blocks_conflicting_snapshot() {
        let resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "eda_codegen",
                    "arguments": {
                        "path": "examples/case1-stm32f103-conflict/snapshot.json"
                    }
                }
            }),
            McpMode::ReadOnly,
            true,
        )
        .expect("response");
        assert!(resp["error"]["message"]
            .as_str()
            .expect("error msg")
            .contains("guardrail blocked codegen"));
    }

    #[test]
    fn monitor_sample_is_blocked_in_read_only_mode() {
        let resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "monitor_sample",
                    "arguments": { "port": "/dev/ttyACM0" }
                }
            }),
            McpMode::ReadOnly,
            true,
        )
        .expect("response");
        assert!(resp["error"]["message"]
            .as_str()
            .expect("error msg")
            .contains("requires `--mode hardware`"));
    }

    #[test]
    fn compact_mode_emits_single_line_json_and_compresses_logs() {
        let resp = handle_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "log_compress",
                    "arguments": {
                        "lines": ["tick", "tick", "tick", "tick", "ERROR: crash"]
                    }
                }
            }),
            McpMode::ReadOnly,
            true,
        )
        .expect("response");
        let text = resp["result"]["content"][0]["text"].as_str().expect("text");
        assert!(
            !text.contains('\n'),
            "compact MCP output must be single-line JSON"
        );
        let parsed: Value = serde_json::from_str(text).expect("json");
        assert_eq!(parsed["lines"], json!(["[x4] tick", "ERROR: crash"]));
    }
}
