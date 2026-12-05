mod checker;
mod codegen;
mod error;
mod loader;
mod mcp;
mod model;

use crate::checker::{check_snapshot, diff_snapshots};
use crate::codegen::{generate_c_header, generate_rust_init};
use crate::error::Result;
use crate::loader::load_snapshot;
use crate::model::Severity;
use clap::{Parser, Subcommand};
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
    /// Run static MCU pin-conflict, SWD, and SYSCLK checks before fabrication.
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
    /// Generate C (`board_pins.h`) and Rust (`board_init.rs`) pin bindings.
    Gen {
        path: PathBuf,
        #[arg(long, default_value = "generated")]
        out_dir: PathBuf,
    },
    /// Start the stdio JSON-RPC 2.0 MCP server for AI Coding Agents.
    Mcp,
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
                    "Check {} ({}): {} ({} error(s), {} warning(s))",
                    report.project,
                    report.mcu,
                    if report.passed { "PASS" } else { "FAIL" },
                    report.errors,
                    report.warnings
                );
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
        Command::Mcp => {
            mcp::run_stdio_server()?;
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
