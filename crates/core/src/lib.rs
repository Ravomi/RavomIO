use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

pub const BOARD: &str = "esp32-c3-devkitm-1";
pub const TARGET: &str = "riscv32imc-unknown-none-elf";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub board: String,
    pub monitor_baud: u32,
}

impl Project {
    pub fn load() -> Result<Self> {
        let text = fs::read_to_string("mio.toml")
            .context("Run mio from a project root containing mio.toml")?;
        let project: Self = toml::from_str(&text).context("Invalid mio.toml")?;
        ensure!(project.board == BOARD, "Only {BOARD} is supported");
        ensure!(project.monitor_baud > 0, "monitor_baud must be positive");
        Ok(project)
    }
}

pub fn scaffold(dir: &Path, board: String, init: bool) -> Result<()> {
    ensure!(board == BOARD, "Only {BOARD} is supported");
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("Expected project directory name")?;
    ensure!(
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Use an ASCII project name starting with a letter"
    );
    let config = toml::to_string(&Project {
        board,
        monitor_baud: 115200,
    })?;
    if init {
        ensure!(
            fs::read_dir(dir)?.next().is_none(),
            "init requires an empty directory"
        );
    } else {
        fs::create_dir(dir).context("Cannot create project; destination must not exist")?;
    }
    fs::create_dir(dir.join("src"))?;
    fs::create_dir(dir.join(".cargo"))?;
    for (path, data) in [
        ("mio.toml", config),
        (
            "Cargo.toml",
            include_str!("../template/manifest.toml").replace("@name@", name),
        ),
        ("src/main.rs", include_str!("../template/main.rs").into()),
        (
            ".cargo/config.toml",
            format!(
                "[build]\ntarget = \"{TARGET}\"\n\n[target.{TARGET}]\nrustflags = [\"-C\", \"link-arg=-Tlinkall.x\"]\n"
            ),
        ),
        (".gitignore", "/target/\n".into()),
    ] {
        use std::io::Write;
        fs::File::create_new(dir.join(path))?.write_all(data.as_bytes())?;
    }
    Ok(())
}
