use clap::{Parser, Subcommand};
use ravomio::checker::{check_snapshot, diff_snapshots};
use ravomio::chip_cfg::{
    builtin_chip_specs, default_chip_config, evaluate_clock, find_pins_for_signal,
    import_stm32_data_json, list_installed_chip_packs, resolve_chip_spec, save_chip_pack,
    solve_clock_for_target,
};
use ravomio::codegen::{generate_c_header, generate_rust_init};
use ravomio::error::Result;
use ravomio::loader::load_snapshot;
use ravomio::mcp;
use ravomio::model::Severity;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "ravomio",
    version,
    about = "让开发硬件像是写前端项目一样优雅简单 — 面向嘉立创 EDA (.eprj3) 的 MCU 校验与 MCP 工具"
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
    /// Generate C (`board_pins.h`) and Rust (`board_init.rs`) pin and clock bindings.
    Gen {
        path: PathBuf,
        #[arg(long, default_value = "generated")]
        out_dir: PathBuf,
    },
    /// Query built-in MCU specs, installed Chip Packs, alternate functions, and clock trees.
    Chip {
        #[command(subcommand)]
        action: ChipAction,
    },
    /// Start the stdio JSON-RPC 2.0 MCP server for AI Coding Agents.
    Mcp,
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
                    "Project: {} ({}) | MCU: {} [{} / {}]",
                    snap.project, snap.revision, snap.mcu.part, snap.mcu.package, snap.mcu.family
                );
                for conn in &snap.connections {
                    let peer = conn.peer.as_deref().unwrap_or("-");
                    println!(
                        "  {:<8} {:<16} net={:<16} peer={}",
                        conn.pin, conn.signal, conn.net, peer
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
                    "Check {} ({} [{}]): {} ({} error(s), {} warning(s))",
                    report.project,
                    report.mcu,
                    report.chip_provenance,
                    if report.passed { "PASS" } else { "FAIL" },
                    report.errors,
                    report.warnings
                );
                if let Some(clk) = &report.clock_plan {
                    println!(
                        "  Clock: SYSCLK={} MHz, HCLK={} MHz, APB1={} MHz, APB2={} MHz (max {} MHz, valid={})",
                        clk.solved_sysclk_mhz,
                        clk.hclk_mhz,
                        clk.apb1_mhz,
                        clk.apb2_mhz,
                        clk.max_sysclk_mhz,
                        clk.valid
                    );
                }
                for f in &report.findings {
                    let tag = match f.severity {
                        Severity::Error => "ERROR",
                        Severity::Warning => "WARN ",
                    };
                    println!("  [{tag}] {}: {}", f.code, f.message);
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
        Command::Gen { path, out_dir } => {
            let snap = load_snapshot(&path)?;
            fs::create_dir_all(&out_dir)?;
            let c_path = out_dir.join("board_pins.h");
            let rs_path = out_dir.join("board_init.rs");
            fs::write(&c_path, generate_c_header(&snap))?;
            fs::write(&rs_path, generate_rust_init(&snap))?;
            println!("Generated {}", c_path.display());
            println!("Generated {}", rs_path.display());
            Ok(true)
        }
        Command::Chip { action } => run_chip_action(action),
        Command::Mcp => {
            mcp::run_stdio_server()?;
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
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}
