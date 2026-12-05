use crate::checker::{check_snapshot, diff_snapshots};
use crate::codegen::{generate_c_header, generate_rust_init};
use crate::error::Result;
use crate::loader::load_snapshot;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;

/// Handle a single JSON-RPC 2.0 MCP request and return an optional response payload.
pub fn handle_request(req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "ravomio",
                "version": env!("CARGO_PKG_VERSION")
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
                    "description": "Generate C (board_pins.h) and Rust (board_init.rs) pin bindings from a schematic snapshot.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    }
                }
            ]
        })),
        "tools/call" => dispatch_tool_call(req.get("params")),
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

fn dispatch_tool_call(params: Option<&Value>) -> std::result::Result<Value, String> {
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
            serde_json::to_string_pretty(&snap).map_err(|e| e.to_string())?
        }
        "eda_check" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let report = check_snapshot(&snap);
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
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
            serde_json::to_string_pretty(&diff).map_err(|e| e.to_string())?
        }
        "eda_codegen" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `path`".to_string())?;
            let snap = load_snapshot(Path::new(path)).map_err(|e| e.to_string())?;
            let bundle = json!({
                "board_pins.h": generate_c_header(&snap),
                "board_init.rs": generate_rust_init(&snap),
            });
            serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())?
        }
        other => return Err(format!("unknown tool: {other}")),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": payload }]
    }))
}

/// Run the stdio JSON-RPC 2.0 MCP server loop until EOF.
pub fn run_stdio_server() -> Result<()> {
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
        if let Some(resp) = handle_request(&req) {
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
    fn lists_all_four_eda_mcp_tools() {
        let resp = handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list"
        }))
        .expect("response");
        let tools = resp["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 4);
        assert!(tools.iter().any(|t| t["name"] == "eda_check"));
        assert!(tools.iter().any(|t| t["name"] == "eda_diff"));
    }
}
