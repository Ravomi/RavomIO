//! Decoupled flash and read-only SPI backup command planner for `probe-rs` and `espflash`.

use crate::chips::resolve_probe_rs_target;
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Structured command plan for flashing or backing up an MCU.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlashPlan {
    pub tool: String,
    pub target: String,
    pub program: String,
    pub args: Vec<String>,
    pub non_destructive: bool,
    pub note: String,
}

impl FlashPlan {
    /// Render the planned shell command as a single human-readable line.
    pub fn display_command(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(self.program.clone());
        parts.extend(self.args.iter().cloned());
        parts.join(" ")
    }

    /// Execute the planned command on the host.
    pub fn execute(&self) -> Result<()> {
        let status = Command::new(&self.program)
            .args(&self.args)
            .status()
            .map_err(|err| {
                AppError::CommandFailed(format!("failed to spawn `{}`: {err}", self.program))
            })?;
        if !status.success() {
            return Err(AppError::CommandFailed(format!(
                "`{}` exited with status {status}",
                self.display_command()
            )));
        }
        Ok(())
    }
}

/// Optional overrides when planning a flash or read-only backup operation.
#[derive(Debug, Clone, Default)]
pub struct FlashOptions {
    pub port: Option<String>,
    pub baud: Option<u32>,
    pub offset: Option<String>,
    pub backup_to: Option<PathBuf>,
}

fn is_espressif_mcu(mcu: &str) -> bool {
    mcu.trim().to_ascii_uppercase().starts_with("ESP32")
}

/// Plan a safe flash or read-only SPI flash backup command for `mcu`.
pub fn plan_flash(mcu: &str, artifact: &Path, opts: &FlashOptions) -> Result<FlashPlan> {
    let mcu_trimmed = mcu.trim();
    if mcu_trimmed.is_empty() {
        return Err(AppError::FlashPlan(
            "MCU name must not be empty".to_string(),
        ));
    }

    if let Some(backup_path) = &opts.backup_to {
        if !is_espressif_mcu(mcu_trimmed) {
            return Err(AppError::FlashPlan(format!(
                "read-only SPI flash backup via `espflash read-flash` is currently supported for ESP32 targets (got `{mcu_trimmed}`)"
            )));
        }
        let mut args = vec!["read-flash".to_string()];
        if let Some(port) = &opts.port {
            args.push("--port".to_string());
            args.push(port.clone());
        }
        if let Some(baud) = opts.baud {
            args.push("--baud".to_string());
            args.push(baud.to_string());
        }
        args.push("0x0".to_string());
        args.push("ALL".to_string());
        args.push(backup_path.display().to_string());
        return Ok(FlashPlan {
            tool: "espflash".to_string(),
            target: mcu_trimmed.to_string(),
            program: "espflash".to_string(),
            args,
            non_destructive: true,
            note: "Read-only full SPI flash backup before any write operation.".to_string(),
        });
    }

    if is_espressif_mcu(mcu_trimmed) {
        let mut args = Vec::new();
        let (non_destructive, note) = if let Some(offset) = &opts.offset {
            args.push("write-bin".to_string());
            if let Some(port) = &opts.port {
                args.push("--port".to_string());
                args.push(port.clone());
            }
            if let Some(baud) = opts.baud {
                args.push("--baud".to_string());
                args.push(baud.to_string());
            }
            args.push(offset.clone());
            args.push(artifact.display().to_string());
            (
                true,
                format!("Non-destructive app-only write at offset {offset} (preserves partition table & NVS)."),
            )
        } else {
            args.push("flash".to_string());
            if let Some(port) = &opts.port {
                args.push("--port".to_string());
                args.push(port.clone());
            }
            if let Some(baud) = opts.baud {
                args.push("--baud".to_string());
                args.push(baud.to_string());
            }
            args.push(artifact.display().to_string());
            (
                false,
                "Full espflash image write (pass --offset 0x10000 for app-only write).".to_string(),
            )
        };
        return Ok(FlashPlan {
            tool: "espflash".to_string(),
            target: mcu_trimmed.to_string(),
            program: "espflash".to_string(),
            args,
            non_destructive,
            note,
        });
    }

    let resolved_target =
        resolve_probe_rs_target([mcu_trimmed]).unwrap_or_else(|| mcu_trimmed.to_string());
    let args = vec![
        "download".to_string(),
        "--chip".to_string(),
        resolved_target.clone(),
        artifact.display().to_string(),
    ];
    Ok(FlashPlan {
        tool: "probe-rs".to_string(),
        target: resolved_target,
        program: "probe-rs".to_string(),
        args,
        non_destructive: false,
        note: "SWD/JTAG flash download via probe-rs.".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_probe_rs_for_stm32_and_resolves_target() {
        let plan = plan_flash(
            "STM32F103C8T6",
            Path::new("target/fw.elf"),
            &FlashOptions::default(),
        )
        .expect("plan stm32");
        assert_eq!(plan.program, "probe-rs");
        assert_eq!(plan.target, "STM32F103C8");
        assert_eq!(
            plan.display_command(),
            "probe-rs download --chip STM32F103C8 target/fw.elf"
        );
    }

    #[test]
    fn plans_non_destructive_esp32_offset_write_and_backup() {
        let write_plan = plan_flash(
            "ESP32-S3",
            Path::new("target/app.bin"),
            &FlashOptions {
                port: Some("/dev/ttyACM0".to_string()),
                baud: Some(460_800),
                offset: Some("0x10000".to_string()),
                backup_to: None,
            },
        )
        .expect("plan esp write");
        assert!(write_plan.non_destructive);
        assert!(write_plan
            .display_command()
            .contains("espflash write-bin --port /dev/ttyACM0 --baud 460800 0x10000"));

        let backup_plan = plan_flash(
            "ESP32-S3",
            Path::new("unused.bin"),
            &FlashOptions {
                port: Some("/dev/ttyACM0".to_string()),
                backup_to: Some(PathBuf::from("backup.bin")),
                ..Default::default()
            },
        )
        .expect("plan backup");
        assert!(backup_plan.non_destructive);
        assert!(backup_plan
            .display_command()
            .contains("espflash read-flash --port /dev/ttyACM0 0x0 ALL backup.bin"));
    }
}
