use anyhow::{Context, Result, ensure};
use cargo_metadata::Message;
use clap::{Args, Parser, Subcommand};
use ravomio_core::{BOARD, Project, TARGET, scaffold};
use std::{env, path::PathBuf, process::Command};

#[derive(Parser)]
#[command(name = "mio", version, about = "RavomIO · Rust firmware for ESP32-C3")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Create an ESP32-C3 project
    #[command(visible_alias = "n")]
    New {
        path: PathBuf,
        /// Include the RavomIO desktop preview and shared counter model
        #[arg(long)]
        ui: bool,
        #[arg(long, default_value=BOARD)]
        board: String,
    },
    /// Initialize an empty directory
    #[command(visible_alias = "i")]
    Init {
        #[arg(long, default_value=BOARD)]
        board: String,
    },
    /// Open this project's RavomIO desktop preview
    Preview,
    /// Simulate the application clock in a desktop window
    Sim {
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=100))]
        speed: u32,
    },
    /// Compile the firmware
    #[command(visible_alias = "b")]
    Build {
        /// Enable CATCAT ST7789 and button wiring
        #[arg(long)]
        catcat: bool,
        #[arg(long)]
        release: bool,
    },
    /// Build and flash the firmware
    #[command(visible_alias = "f")]
    Flash(Upload),
    /// Build, flash and monitor
    #[command(visible_alias = "r")]
    Run(Upload),
    /// Open the serial monitor
    #[command(visible_alias = "m")]
    Monitor {
        #[arg(short, long)]
        port: Option<String>,
        #[arg(short,long,value_parser=clap::value_parser!(u32).range(1..))]
        baud: Option<u32>,
    },
    /// Remove Cargo build artifacts
    #[command(visible_alias = "c")]
    Clean,
    /// Check the host toolchain
    Doctor,
}

#[derive(Args)]
struct Upload {
    /// Enable CATCAT ST7789 and button wiring
    #[arg(long)]
    catcat: bool,
    #[arg(long)]
    release: bool,
    #[arg(short, long)]
    port: Option<String>,
}

fn execute(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("Cannot start {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?}: {status}");
    Ok(())
}

fn build(release: bool, catcat: bool) -> Result<PathBuf> {
    let mut cargo = Command::new("cargo");
    cargo.args([
        "build",
        "--target",
        TARGET,
        "--message-format=json-render-diagnostics",
    ]);
    if catcat {
        cargo.args(["--features", "catcat"]);
    }
    if release {
        cargo.arg("--release");
    }
    let output = cargo
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("Cannot launch Cargo")?;
    ensure!(output.status.success(), "Cargo build failed");
    let mut images = Vec::new();
    for msg in Message::parse_stream(output.stdout.as_slice()) {
        if let Message::CompilerArtifact(a) = msg?
            && a.target.is_bin()
            && let Some(path) = a.executable
        {
            images.push(path.into_std_path_buf());
        }
    }
    ensure!(
        images.len() == 1,
        "Expected one firmware binary, found {}",
        images.len()
    );
    Ok(images.remove(0))
}

fn device(action: &str, port: Option<String>) -> Command {
    let mut cmd = Command::new("espflash");
    cmd.args([action, "--chip", "esp32c3"]);
    if let Some(p) = port {
        cmd.arg("--port").arg(p);
    }
    cmd
}

fn upload(opts: Upload, monitor: bool) -> Result<()> {
    let project = Project::load()?;
    let image = build(opts.release, opts.catcat)?;
    let mut cmd = device("flash", opts.port);
    if monitor {
        cmd.args(["--monitor", "--monitor-baud"])
            .arg(project.monitor_baud.to_string());
    }
    execute(cmd.arg(image))
}

fn doctor() -> Result<()> {
    let mut healthy = true;
    for tool in ["cargo", "rustc", "espflash"] {
        let ok = Command::new(tool)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        println!(
            "{tool}: {}",
            if ok { "OK" } else { "missing or unavailable" }
        );
        healthy &= ok;
    }
    let installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .context("Cannot run rustup")?;
    ensure!(installed.status.success(), "rustup target list failed");
    ensure!(
        String::from_utf8_lossy(&installed.stdout)
            .lines()
            .any(|s| s == TARGET),
        "Missing target. Run: rustup target add {TARGET}"
    );
    println!("{TARGET}: OK");
    ensure!(healthy, "Missing required tools");
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Action::New { path, board, ui } => scaffold(&path, board, false, ui),
        Action::Init { board } => scaffold(&env::current_dir()?, board, true, false),
        action @ (Action::Preview | Action::Sim { .. }) => {
            Project::load()?;
            let manifest = "preview/Cargo.toml";
            ensure!(
                std::path::Path::new(manifest).is_file(),
                "No preview found. Create a UI project with `mio new dashboard --ui`."
            );
            let host = Command::new("rustc")
                .args(["--print", "host-tuple"])
                .output()?;
            ensure!(host.status.success(), "Cannot detect rustc host target");
            let mut cargo = Command::new("cargo");
            cargo.args([
                "run",
                "--manifest-path",
                manifest,
                "--target",
                std::str::from_utf8(&host.stdout)?.trim(),
            ]);
            if let Action::Sim { speed } = action {
                ensure!(
                    std::path::Path::new("preview/sim.rs").is_file(),
                    "This project has no simulator. Generate a new --ui project."
                );
                cargo.args(["--", "--sim"]).arg(speed.to_string());
            }
            execute(&mut cargo)
        }
        Action::Doctor => doctor(),
        Action::Build { release, catcat } => {
            Project::load()?;
            println!("{}", build(release, catcat)?.display());
            Ok(())
        }
        Action::Flash(opts) => upload(opts, false),
        Action::Run(opts) => upload(opts, true),
        Action::Monitor { port, baud } => {
            let project = Project::load()?;
            execute(
                device("monitor", port)
                    .arg("--monitor-baud")
                    .arg(baud.unwrap_or(project.monitor_baud).to_string()),
            )
        }
        Action::Clean => {
            Project::load()?;
            execute(Command::new("cargo").arg("clean"))
        }
    }
}
