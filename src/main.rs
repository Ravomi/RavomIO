use clap::{Parser, Subcommand};
use ravomio::checker::{check_snapshot, diff_snapshots};
use ravomio::chip_cfg::{
    builtin_chip_specs, default_chip_config, evaluate_clock, find_pins_for_signal,
    import_stm32_data_json, list_installed_chip_packs, resolve_chip_spec, save_chip_pack,
    solve_clock_for_target,
};
use ravomio::codegen::{generate_c_header, generate_rust_init};
use ravomio::eco::plan_eco;
use ravomio::error::Result;
use ravomio::flash::{plan_flash, FlashOptions};
use ravomio::loader::load_snapshot;
use ravomio::mcp::{self, McpMode};
use ravomio::model::Severity;
use ravomio::monitor::{
    annotate_lines_with_symbols, build_bench_evidence, compress_serial_lines,
    list_serial_port_details, sample_serial_session, BenchEvidence, ResetStrategy,
};
use ravomio::pack::{build_board_pack, write_board_pack};
use ravomio::size::{
    diff_memory_reports, inspect_elf_memory, inspect_or_load_report, save_report_json,
    MemoryBudget, SymbolResolver,
};
use ravomio::style;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "mio",
    version,
    styles = style::clap_styles(),
    about = "Make hardware development as clean as frontend — EasyEDA (.eprj3) MCU validator, codegen, ECO, and MCP CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Inspect MCU metadata and pin connections from a schematic snapshot.
    Inspect {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run static MCU pin-conflict, AF compatibility, SWD, and clock-tree checks before fabrication.
    Check {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Diff two schematic revisions and list remapped, added, or removed MCU pins.
    Diff {
        before: PathBuf,
        after: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Generate C (`board_pins.h`) and Rust (`board_init.rs`) pin and clock bindings after pre-flight checks.
    Gen {
        path: PathBuf,
        #[arg(long, default_value = "generated")]
        out_dir: PathBuf,
        /// Preview generated output paths and byte sizes without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Bypass pre-flight check errors and generate anyway.
        #[arg(long)]
        force: bool,
    },
    /// Query built-in MCU specs, installed Chip Packs, alternate functions, and clock trees.
    Chip {
        #[command(subcommand)]
        action: ChipAction,
    },
    /// Analyze ELF firmware Flash/RAM footprint, PT_LOAD segments, symbols, diffs, and budgets.
    Size {
        /// Path to the firmware ELF binary.
        elf: PathBuf,
        /// Number of largest sections to display.
        #[arg(long, default_value_t = 10)]
        top: usize,
        /// Display the top N largest `.symtab` symbols (with Rust demangling).
        #[arg(long, default_value_t = 0)]
        symbols: usize,
        /// Display `PT_LOAD` program header segments and LMA/VMA mapping.
        #[arg(long)]
        segments: bool,
        /// Compare against a baseline ELF binary or saved JSON report.
        #[arg(long)]
        diff: Option<PathBuf>,
        /// Number of largest symbol size deltas to display when `--diff` is set.
        #[arg(long, default_value_t = 10)]
        diff_symbols: usize,
        /// Save the current ELF memory report as a JSON baseline snapshot.
        #[arg(long)]
        save_baseline: Option<PathBuf>,
        /// Fail with exit code 1 if Flash usage exceeds this limit (bytes).
        #[arg(long)]
        max_flash: Option<u64>,
        /// Fail with exit code 1 if static RAM usage exceeds this limit (bytes).
        #[arg(long)]
        max_ram: Option<u64>,
        /// Fail with exit code 1 if `.stack` reservation is below this limit (bytes).
        #[arg(long)]
        min_stack: Option<u64>,
        /// Fail with exit code 1 if any single symbol exceeds this limit (bytes).
        #[arg(long)]
        max_symbol: Option<u64>,
        /// Output structured JSON report.
        #[arg(long)]
        json: bool,
    },
    /// Discover connected host USB/serial devices.
    Device {
        #[command(subcommand)]
        action: DeviceAction,
    },
    /// Plan or execute MCU flashing / read-only SPI backup (`probe-rs` / `espflash`).
    Flash {
        /// Firmware ELF or BIN path (ignored when `--backup` is set).
        artifact: PathBuf,
        /// Target MCU part name (e.g. `STM32F103C8T6`, `ESP32-S3`).
        #[arg(long)]
        mcu: String,
        /// Serial port override for ESP32 flashing/backup.
        #[arg(long)]
        port: Option<String>,
        /// Serial baud rate override.
        #[arg(long)]
        baud: Option<u32>,
        /// Non-destructive app partition offset (e.g. `0x10000` for ESP32).
        #[arg(long)]
        offset: Option<String>,
        /// Read-only SPI flash backup destination path (`espflash read-flash`).
        #[arg(long)]
        backup: Option<PathBuf>,
        /// Preview the planned flash command without executing it.
        #[arg(long)]
        dry_run: bool,
        /// Output structured JSON plan.
        #[arg(long)]
        json: bool,
    },
    /// Capture serial output with optional safe reset, ELF backtrace decoding, and `evidence.json` export.
    Monitor {
        /// Serial port device path (e.g. `/dev/ttyACM0`).
        #[arg(long)]
        port: String,
        /// Serial baud rate.
        #[arg(long, default_value_t = 115_200)]
        baud: u32,
        /// Optional MCU name recorded in bench evidence.
        #[arg(long)]
        mcu: Option<String>,
        /// Optional firmware ELF for live crash backtrace symbol decoding.
        #[arg(long)]
        elf: Option<PathBuf>,
        /// Optional hardware reset strategy (`esp-usb-jtag` or `esptool-classic`).
        #[arg(long)]
        reset: Option<String>,
        /// Capture window duration in milliseconds.
        #[arg(long, default_value_t = 1500)]
        duration_ms: u64,
        /// Optional commands sent after boot capture (repeatable).
        #[arg(long)]
        cmd: Vec<String>,
        /// Stop early once a line contains this pattern.
        #[arg(long)]
        until: Option<String>,
        /// Save structured bench evidence (`evidence.json`) for `mio eco`.
        #[arg(long)]
        save_evidence: Option<PathBuf>,
        /// Output structured JSON evidence.
        #[arg(long)]
        json: bool,
    },
    /// Generate an auditable Rev A -> Rev B Hardware ECO plan from schematic, bench evidence, and ELF usage.
    Eco {
        /// Schematic snapshot path.
        path: PathBuf,
        /// Optional bench debugging evidence JSON (`evidence.json`).
        #[arg(long)]
        evidence: Option<PathBuf>,
        /// Optional firmware ELF or saved JSON memory report.
        #[arg(long)]
        elf: Option<PathBuf>,
        /// Optional MCU Flash capacity ceiling (bytes) for headroom checks.
        #[arg(long)]
        flash_capacity: Option<u64>,
        /// Output structured JSON ECO report.
        #[arg(long)]
        json: bool,
    },
    /// Generate an AI-Ready Board Pack (BOARD_AI.md, SKILL.md, C/Rust BSP, platformio.ini, board_pack.json).
    Pack {
        /// Verified schematic snapshot path.
        path: PathBuf,
        /// Output directory for the board pack.
        #[arg(long, default_value = "board-pack")]
        out_dir: PathBuf,
        /// Optional bench evidence JSON to embed caveats.
        #[arg(long)]
        evidence: Option<PathBuf>,
        /// Optional ELF or JSON memory report baseline.
        #[arg(long)]
        elf: Option<PathBuf>,
        /// Preview generated files without writing to disk.
        #[arg(long)]
        dry_run: bool,
        /// Bypass pre-flight static check errors.
        #[arg(long)]
        force: bool,
        /// Output structured JSON bundle summary.
        #[arg(long)]
        json: bool,
    },
    /// Deduplicate noisy serial or compiler logs in rtk style and report token/byte savings.
    Compress {
        /// Path to the raw log file.
        path: PathBuf,
        /// Output structured JSON with compression stats.
        #[arg(long)]
        json: bool,
    },
    /// Start the stdio JSON-RPC 2.0 MCP server for AI Coding Agents.
    Mcp {
        /// Permission tier (`read-only` by default).
        #[arg(long, value_enum, default_value_t = McpMode::ReadOnly)]
        mode: McpMode,
        /// Emit pretty-printed JSON payloads instead of compact token-saving JSON.
        #[arg(long)]
        pretty: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DeviceAction {
    /// List detected USB/serial devices.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ChipAction {
    /// List built-in MCU specs and user-installed Chip Packs.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Inspect one MCU's package, provenance, candidate pins for a signal, and solved clock tree.
    Inspect {
        mcu: String,
        #[arg(long)]
        family: Option<String>,
        #[arg(long)]
        signal: Option<String>,
        #[arg(long)]
        target_mhz: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Import an Embassy `stm32-data-generated` chip JSON file into a Ravomio Chip Pack.
    ImportStm32 {
        path: PathBuf,
        #[arg(long)]
        package: Option<String>,
        #[arg(long)]
        save: bool,
        #[arg(long)]
        json: bool,
    },
}

fn run(cli: Cli) -> Result<bool> {
    match cli.command {
        Command::Inspect { path, json } => {
            let snap = load_snapshot(&path)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&snap)?);
            } else {
                println!(
                    "{} {} {}  MCU: {} {}",
                    style::bold_cyan("◆"),
                    style::bold_cyan(&snap.project),
                    style::dim(&format!("({})", snap.revision)),
                    style::bold_green(&snap.mcu.part),
                    style::dim(&format!("[{} / {}]", snap.mcu.package, snap.mcu.family))
                );
                for conn in &snap.connections {
                    let peer = conn.peer.as_deref().unwrap_or("-");
                    println!(
                        "  {} {:<16} {}={:<16} {}={}",
                        style::bold_yellow(&format!("{:<8}", conn.pin)),
                        conn.signal,
                        style::dim("net"),
                        conn.net,
                        style::dim("peer"),
                        peer
                    );
                }
            }
            Ok(true)
        }
        Command::Check { path, json } => {
            let snap = load_snapshot(&path)?;
            let report = check_snapshot(&snap);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} {} {} ({} error(s), {} warning(s))",
                    if report.passed {
                        style::badge_pass()
                    } else {
                        style::badge_fail()
                    },
                    style::bold_cyan(&report.project),
                    style::dim(&format!("{} [{}]", report.mcu, report.chip_provenance)),
                    report.errors,
                    report.warnings
                );
                if let Some(clk) = &report.clock_plan {
                    println!(
                        "  {} SYSCLK={} MHz, HCLK={} MHz, APB1={} MHz, APB2={} MHz {}",
                        style::bold_green("Clock:"),
                        clk.solved_sysclk_mhz,
                        clk.hclk_mhz,
                        clk.apb1_mhz,
                        clk.apb2_mhz,
                        style::dim(&format!(
                            "(max {} MHz, valid={})",
                            clk.max_sysclk_mhz, clk.valid
                        ))
                    );
                }
                for f in &report.findings {
                    let tag = match f.severity {
                        Severity::Error => style::badge_error(),
                        Severity::Warning => style::badge_warn(),
                    };
                    println!(
                        "  [{tag}] {} {}: {}",
                        f.code,
                        style::dim(&format!("({:?})", f.provenance)),
                        f.message
                    );
                }
            }
            Ok(report.passed)
        }
        Command::Diff {
            before,
            after,
            json,
        } => {
            let b = load_snapshot(&before)?;
            let a = load_snapshot(&after)?;
            let report = diff_snapshots(&b, &a);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Diff {} -> {} ({} change(s), mcu_changed={})",
                    report.before_project,
                    report.after_project,
                    report.changes.len(),
                    report.mcu_changed
                );
                for c in &report.changes {
                    println!(
                        "  [{}] {}: {} -> {}",
                        c.kind,
                        c.signal,
                        c.old_pin.as_deref().unwrap_or("-"),
                        c.new_pin.as_deref().unwrap_or("-")
                    );
                }
            }
            Ok(true)
        }
        Command::Gen {
            path,
            out_dir,
            dry_run,
            force,
        } => {
            let snap = load_snapshot(&path)?;
            let check = check_snapshot(&snap);
            if !check.passed && !force {
                eprintln!(
                    "Blocked codegen: {} error(s) in {} (fix conflicts first or pass --force)",
                    check.errors, snap.project
                );
                for f in &check.findings {
                    if f.severity == Severity::Error {
                        eprintln!("  [ERROR] {}: {}", f.code, f.message);
                    }
                }
                return Ok(false);
            }
            let c_code = generate_c_header(&snap);
            let rs_code = generate_rust_init(&snap);
            let c_path = out_dir.join("board_pins.h");
            let rs_path = out_dir.join("board_init.rs");
            if dry_run {
                println!(
                    "[dry-run] would write {} ({} B)",
                    c_path.display(),
                    c_code.len()
                );
                println!(
                    "[dry-run] would write {} ({} B)",
                    rs_path.display(),
                    rs_code.len()
                );
                return Ok(true);
            }
            fs::create_dir_all(&out_dir)?;
            fs::write(&c_path, c_code)?;
            fs::write(&rs_path, rs_code)?;
            println!("Generated {}", c_path.display());
            println!("Generated {}", rs_path.display());
            Ok(true)
        }
        Command::Chip { action } => run_chip_action(action),
        Command::Size {
            elf,
            top,
            symbols,
            segments,
            diff,
            diff_symbols,
            save_baseline,
            max_flash,
            max_ram,
            min_stack,
            max_symbol,
            json,
        } => {
            let report = inspect_elf_memory(&elf)?;
            let budget = MemoryBudget {
                max_flash_bytes: max_flash,
                max_ram_bytes: max_ram,
                min_stack_bytes: min_stack,
                max_symbol_bytes: max_symbol,
            };
            let budget_opt = budget.has_any().then_some(&budget);
            let budget_res = budget.validate(&report);

            let diff_report = if let Some(base_path) = &diff {
                let before = inspect_or_load_report(base_path)?;
                Some(diff_memory_reports(&before, &report))
            } else {
                None
            };

            if let Some(save_path) = &save_baseline {
                save_report_json(save_path, &report)?;
            }

            if json {
                let out = serde_json::json!({
                    "elf": elf,
                    "report": report,
                    "diff": diff_report,
                    "budget_passed": budget_res.is_ok(),
                    "budget_error": budget_res.as_ref().err().map(ToString::to_string),
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!("{}", report.format_detailed(None, None, budget_opt, top));
                if segments {
                    let seg_tbl = report.format_segments_table();
                    if !seg_tbl.is_empty() {
                        println!("\n{seg_tbl}");
                    }
                }
                if symbols > 0 {
                    let sym_tbl = report.format_symbols_table(symbols);
                    if !sym_tbl.is_empty() {
                        println!("\n{sym_tbl}");
                    }
                }
                if let Some(d) = &diff_report {
                    println!("\n{}", d.format_detailed(top));
                    if diff_symbols > 0 {
                        let sd = d.format_symbol_deltas(diff_symbols);
                        if !sd.is_empty() {
                            println!("\n{sd}");
                        }
                    }
                }
                if let Err(err) = &budget_res {
                    eprintln!("Budget check FAILED: {err}");
                }
            }
            Ok(budget_res.is_ok())
        }
        Command::Device { action } => match action {
            DeviceAction::List { json } => {
                let devices = list_serial_port_details();
                if json {
                    println!("{}", serde_json::to_string_pretty(&devices)?);
                } else if devices.is_empty() {
                    println!("No USB/serial devices detected.");
                } else {
                    println!("Detected serial devices ({}):", devices.len());
                    for d in &devices {
                        println!("  {:<24} {}", d.path, d.description);
                    }
                }
                Ok(true)
            }
        },
        Command::Flash {
            artifact,
            mcu,
            port,
            baud,
            offset,
            backup,
            dry_run,
            json,
        } => {
            let opts = FlashOptions {
                port,
                baud,
                offset,
                backup_to: backup,
            };
            let plan = plan_flash(&mcu, &artifact, &opts)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                println!("Tool: {} | Target: {}", plan.tool, plan.target);
                println!("Command: {}", plan.display_command());
                println!("Note: {}", plan.note);
            }
            if !dry_run {
                plan.execute()?;
            }
            Ok(true)
        }
        Command::Monitor {
            port,
            baud,
            mcu,
            elf,
            reset,
            duration_ms,
            cmd,
            until,
            save_evidence,
            json,
        } => {
            let reset_strategy = match reset.as_deref() {
                Some(r) => Some(ResetStrategy::parse(r)?),
                None => None,
            };
            let resolver = match elf.as_deref() {
                Some(p) => Some(SymbolResolver::from_elf(p)?),
                None => None,
            };
            let (lines, matched) = sample_serial_session(
                &port,
                baud,
                reset_strategy,
                duration_ms,
                &cmd,
                until.as_deref(),
            )?;
            let evidence = build_bench_evidence(
                &port,
                baud,
                mcu,
                reset_strategy,
                lines.clone(),
                matched,
                resolver.as_ref(),
            );
            if let Some(ev_path) = save_evidence {
                if let Some(parent) = ev_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&ev_path, serde_json::to_string_pretty(&evidence)?)?;
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&evidence)?);
            } else {
                let rendered = match &resolver {
                    Some(r) => annotate_lines_with_symbols(&lines, r),
                    None => lines,
                };
                for line in rendered {
                    println!("{line}");
                }
                if !evidence.symptoms.is_empty() {
                    eprintln!("Detected {} bench symptom(s):", evidence.symptoms.len());
                    for s in &evidence.symptoms {
                        eprintln!("  [{}] {}", s.code, s.summary);
                    }
                }
            }
            Ok(true)
        }
        Command::Eco {
            path,
            evidence,
            elf,
            flash_capacity,
            json,
        } => {
            let snap = load_snapshot(&path)?;
            let ev_opt: Option<BenchEvidence> = match evidence.as_deref() {
                Some(p) => Some(serde_json::from_str(&fs::read_to_string(p)?)?),
                None => None,
            };
            let elf_opt = match elf.as_deref() {
                Some(p) => Some(inspect_or_load_report(p)?),
                None => None,
            };
            let report = plan_eco(&snap, ev_opt.as_ref(), elf_opt.as_ref(), flash_capacity);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} {} ({}) — {} action(s), human approval required: {}",
                    style::bold_cyan("ECO Plan:"),
                    style::bold_green(&report.project),
                    style::dim(&format!("{} [{}]", report.mcu, report.chip_provenance)),
                    report.actions.len(),
                    style::bold_yellow(&report.requires_human_approval.to_string())
                );
                for a in &report.actions {
                    println!(
                        "  {} target={} {}",
                        style::bold_yellow(&format!(
                            "[{} | {:?} | {:?}]",
                            a.id, a.priority, a.domain
                        )),
                        style::bold_cyan(&a.target),
                        style::dim(&format!("({})", a.evidence_source))
                    );
                    println!("    {} {}", style::dim("reason:"), a.reason);
                    println!("    {} {}", style::bold_green("action:"), a.recommendation);
                }
            }
            Ok(true)
        }
        Command::Pack {
            path,
            out_dir,
            evidence,
            elf,
            dry_run,
            force,
            json,
        } => {
            let snap = load_snapshot(&path)?;
            let ev_opt: Option<BenchEvidence> = match evidence.as_deref() {
                Some(p) => Some(serde_json::from_str(&fs::read_to_string(p)?)?),
                None => None,
            };
            let elf_opt = match elf.as_deref() {
                Some(p) => Some(inspect_or_load_report(p)?),
                None => None,
            };
            let bundle = build_board_pack(&snap, ev_opt.as_ref(), elf_opt.as_ref())?;
            if !bundle.check_report.passed && !force {
                eprintln!(
                    "Blocked board pack: {} error(s) in {} (fix conflicts first or pass --force)",
                    bundle.check_report.errors, bundle.project
                );
                for f in &bundle.check_report.findings {
                    if f.severity == Severity::Error {
                        eprintln!("  [ERROR] {}: {}", f.code, f.message);
                    }
                }
                return Ok(false);
            }
            if dry_run {
                if json {
                    println!("{}", serde_json::to_string_pretty(&bundle)?);
                } else {
                    println!(
                        "[dry-run] AI-Ready Board Pack for {} ({} files):",
                        bundle.project,
                        bundle.files.len()
                    );
                    for f in &bundle.files {
                        println!(
                            "  {} ({} B)",
                            out_dir.join(&f.relative_path).display(),
                            f.content.len()
                        );
                    }
                }
                return Ok(true);
            }
            let written = write_board_pack(&bundle, &out_dir)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&bundle)?);
            } else {
                println!(
                    "Packed AI-Ready Board Pack for {} ({} files):",
                    bundle.project,
                    written.len()
                );
                for p in written {
                    println!("  {}", p.display());
                }
            }
            Ok(true)
        }
        Command::Compress { path, json } => {
            let raw_lines: Vec<String> = fs::read_to_string(&path)?
                .lines()
                .map(str::to_string)
                .collect();
            let (lines, stats) = compress_serial_lines(&raw_lines);
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&serde_json::json!({
                        "stats": stats,
                        "lines": lines,
                    }))?
                );
            } else {
                println!(
                    "{} {} -> {} lines ({} -> {} B, saved {:.1}%)",
                    style::bold_green("Compressed:"),
                    stats.raw_lines,
                    stats.kept_lines,
                    stats.raw_bytes,
                    stats.compact_bytes,
                    stats.saved_pct
                );
                for line in lines {
                    println!("  {line}");
                }
            }
            Ok(true)
        }
        Command::Mcp { mode, pretty } => {
            mcp::run_stdio_server(mode, !pretty)?;
            Ok(true)
        }
    }
}

fn run_chip_action(action: ChipAction) -> Result<bool> {
    match action {
        ChipAction::List { json } => {
            let mut specs = list_installed_chip_packs();
            specs.extend(builtin_chip_specs());
            if json {
                let rows: Vec<_> = specs
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "mcu": s.mcu,
                            "package": s.package,
                            "core": s.core,
                            "pins": s.pins.len(),
                            "max_sysclk_mhz": s.clock.max_sysclk_mhz,
                            "provenance": s.provenance.label(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                println!("Available MCU specs ({}):", specs.len());
                for s in &specs {
                    println!(
                        "  {:<18} {:<10} {:<12} {:>3} pins  max {:>3} MHz  [{}]",
                        s.mcu,
                        s.package,
                        s.core,
                        s.pins.len(),
                        s.clock.max_sysclk_mhz,
                        s.provenance.label()
                    );
                }
            }
            Ok(true)
        }
        ChipAction::Inspect {
            mcu,
            family,
            signal,
            target_mhz,
            json,
        } => {
            let spec = resolve_chip_spec(&mcu, family.as_deref());
            let candidates = signal.as_deref().map(|s| find_pins_for_signal(&spec, s));
            let solved_cfg = match target_mhz {
                Some(mhz) => solve_clock_for_target(&spec.clock, spec.clock.default_hse_mhz, mhz),
                None => default_chip_config(&spec).clock,
            };
            let clock_report = evaluate_clock(&spec.clock, &solved_cfg);
            if json {
                let out = serde_json::json!({
                    "mcu": spec.mcu,
                    "core": spec.core,
                    "package": spec.package,
                    "provenance": spec.provenance.label(),
                    "pin_count": spec.pins.len(),
                    "max_sysclk_mhz": spec.clock.max_sysclk_mhz,
                    "signal_candidates": candidates,
                    "clock_report": clock_report,
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!(
                    "MCU: {} ({}, {}) | {} pins | max {} MHz | Provenance: {}",
                    spec.mcu,
                    spec.package,
                    spec.core,
                    spec.pins.len(),
                    spec.clock.max_sysclk_mhz,
                    spec.provenance.label()
                );
                if let (Some(sig), Some(pins)) = (signal.as_deref(), candidates.as_ref()) {
                    let list = if pins.is_empty() {
                        "(none)".to_string()
                    } else {
                        pins.join(", ")
                    };
                    println!("  Signal `{sig}` candidate pins: {list}");
                }
                println!(
                    "  Solved Clock: SYSCLK={} MHz (valid={})",
                    clock_report.sysclk_mhz,
                    clock_report.is_valid()
                );
                for d in &clock_report.domains {
                    println!(
                        "    {:<16} {:<12} {}  ({})",
                        d.name,
                        d.freq_label,
                        if d.within_spec { "OK" } else { "OUT-OF-SPEC" },
                        d.detail
                    );
                }
            }
            Ok(true)
        }
        ChipAction::ImportStm32 {
            path,
            package,
            save,
            json,
        } => {
            let text = fs::read_to_string(&path)?;
            let spec = import_stm32_data_json(&text, package.as_deref())?;
            let saved_path = if save {
                Some(save_chip_pack(&spec)?)
            } else {
                None
            };
            if json {
                let out = serde_json::json!({
                    "mcu": spec.mcu,
                    "package": spec.package,
                    "pin_count": spec.pins.len(),
                    "provenance": spec.provenance.label(),
                    "saved_path": saved_path,
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!(
                    "Imported {} ({}, {} pins, {})",
                    spec.mcu,
                    spec.package,
                    spec.pins.len(),
                    spec.provenance.label()
                );
                if let Some(p) = saved_path {
                    println!("Saved Chip Pack to {}", p.display());
                }
            }
            Ok(true)
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(err) => {
            eprintln!("{} {err}", style::bold_red("error:"));
            ExitCode::from(2)
        }
    }
}
