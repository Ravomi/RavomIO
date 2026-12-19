use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

pub mod int01;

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

pub fn validate_scaffold_target(dir: &Path, board: &str, init: bool) -> Result<String> {
    ensure!(
        board == BOARD,
        "不支持开发板 `{board}`（当前仅支持 `{BOARD}`）"
    );
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("需要有效的项目目录名称")?;
    ensure!(
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "项目目录名 `{name}` 需以英文字母开头，且仅包含 ASCII 字母、数字、`-` 或 `_`"
    );
    if init {
        ensure!(
            fs::read_dir(dir)?.next().is_none(),
            "当前目录 {} 非空；`mio init` 仅允许空目录（已有文件未修改）",
            dir.display()
        );
    } else {
        ensure!(
            !dir.exists(),
            "目标路径 {} 已存在（已有文件未修改）",
            dir.display()
        );
        if let Some(parent) = dir.parent()
            && !parent.as_os_str().is_empty()
        {
            ensure!(
                parent.is_dir(),
                "父目录 {} 不存在",
                parent.display()
            );
        }
    }
    Ok(name.to_owned())
}

pub fn scaffold(dir: &Path, board: String, init: bool, ui: bool) -> Result<()> {
    let name = validate_scaffold_target(dir, &board, init)?;
    let config = toml::to_string(&Project {
        board,
        monitor_baud: 115200,
    })?;
    if !init {
        fs::create_dir(dir)
            .with_context(|| format!("无法创建项目目录 {}；目标路径必须不存在", dir.display()))?;
    }
    write_scaffold_files(dir, &name, config, ui).with_context(|| {
        format!(
            "写入工程中断，残留路径：{}（未自动删除任何目录，请检查后处理）",
            dir.display()
        )
    })
}

fn write_scaffold_files(dir: &Path, name: &str, config: String, ui: bool) -> Result<()> {
    fs::create_dir(dir.join("src"))?;
    fs::create_dir(dir.join(".cargo"))?;
    let mut manifest = include_str!("../template/manifest.toml").replace("@name@", name);
    if ui {
        manifest
            .push_str("exclude = [\"runtime\"]\n\n[dependencies.ravomio-ui]\npath = \"runtime/crates/ui\"\n\n[dependencies.embedded-hal]\nversion = \"1\"\noptional = true\n\n[features]\ncatcat = [\"dep:embedded-hal\"]\n");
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
        let runtime: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/runtime.rs"));
        for &(path, source) in runtime {
            let dest = dir.join(path);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::write(dest, source)?;
        }
        let mut workspace: toml::Table = toml::from_str(include_str!("../../../Cargo.toml"))?;
        workspace["workspace"]["members"] = toml::Value::try_from(["crates/*"])?;
        files.extend([
            ("runtime/Cargo.toml", toml::to_string(&workspace)?),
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
