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

pub fn scaffold(dir: &Path, board: String, init: bool, ui: bool) -> Result<()> {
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
    let mut manifest = include_str!("../template/manifest.toml").replace("@name@", name);
    if ui {
        manifest
            .push_str("\n[dependencies.ravomio-ui]\npath = \"ui\"\n\n[dependencies.embedded-hal]\nversion = \"1\"\noptional = true\n\n[features]\ncatcat = [\"dep:embedded-hal\"]\n");
    }
    let mut files: Vec<(&str, String)> = vec![
        ("mio.toml", config),
        ("Cargo.toml", manifest),
        (
            "src/main.rs",
            if ui {
                include_str!("../template/dashboard.rs")
            } else {
                include_str!("../template/main.rs")
            }
            .into(),
        ),
        (
            ".cargo/config.toml",
            format!(
                "[build]\ntarget = \"{TARGET}\"\n\n[target.{TARGET}]\nrustflags = [\"-C\", \"link-arg=-Tlinkall.x\"]\n"
            ),
        ),
        (".gitignore", "target/\n".into()),
    ];
    if ui {
        fs::create_dir(dir.join("preview"))?;
        fs::create_dir_all(dir.join("ui/src"))?;
        files.extend([
            ("ui/Cargo.toml", include_str!("../../ui/Cargo.toml").into()),
            ("ui/src/lib.rs", include_str!("../../ui/src/lib.rs").into()),
            ("src/view.rs", include_str!("../template/view.rs").into()),
            (
                "src/catcat.rs",
                include_str!("../template/catcat.rs").into(),
            ),
            ("src/model.rs", include_str!("../template/model.rs").into()),
            (
                "preview/Cargo.toml",
                include_str!("../template/preview.toml").into(),
            ),
            ("preview/sim.rs", include_str!("../template/sim.rs").into()),
            (
                "preview/main.rs",
                include_str!("../template/preview.rs").into(),
            ),
        ]);
    }
    for (path, data) in files {
        use std::io::Write;
        fs::File::create_new(dir.join(path))?.write_all(data.as_bytes())?;
    }
    Ok(())
}
