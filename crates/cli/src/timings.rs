use serde::Serialize;
use std::{
    fmt::Write as _,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseStatus {
    Measured,
    Merged,
    Timeout,
    Unmeasured,
    Failed,
    Skipped,
}

impl PhaseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Merged => "merged",
            Self::Timeout => "timeout",
            Self::Unmeasured => "unmeasured",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TimingPhase {
    pub name: &'static str,
    pub label: &'static str,
    pub status: PhaseStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunTimingsReport {
    pub schema_version: u32,
    pub command: &'static str,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<String>,
    pub target: &'static str,
    pub profile: &'static str,
    pub catcat: bool,
    pub total_ms: u64,
    pub phases: Vec<TimingPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_output_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub enum BootOutcome {
    Matched { duration_ms: u64, line: String },
    Timeout { timeout_secs: u64 },
    Unmeasured { reason: String },
    Skipped,
}

pub struct TimingsInput {
    pub board: Option<String>,
    pub target: &'static str,
    pub profile: &'static str,
    pub catcat: bool,
    pub total_ms: u64,
    pub cli_ms: Option<u64>,
    pub cli_failed: bool,
    pub build_ms: Option<u64>,
    pub build_failed: bool,
    pub flash_ms: Option<u64>,
    pub flash_failed: bool,
    pub boot: BootOutcome,
    pub error: Option<String>,
}

pub fn build_report(input: TimingsInput) -> RunTimingsReport {
    let cli_phase = match (input.cli_ms, input.cli_failed) {
        (Some(ms), true) => TimingPhase {
            name: "cli",
            label: "CLI 准备",
            status: PhaseStatus::Failed,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (Some(ms), false) => TimingPhase {
            name: "cli",
            label: "CLI 准备",
            status: PhaseStatus::Measured,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (None, _) => TimingPhase {
            name: "cli",
            label: "CLI 准备",
            status: PhaseStatus::Unmeasured,
            duration_ms: None,
            merged_into: None,
            note: None,
        },
    };

    let build_phase = match (input.build_ms, input.build_failed) {
        (Some(ms), true) => TimingPhase {
            name: "build",
            label: "构建 (Cargo)",
            status: PhaseStatus::Failed,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (Some(ms), false) => TimingPhase {
            name: "build",
            label: "构建 (Cargo)",
            status: PhaseStatus::Measured,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (None, _) => TimingPhase {
            name: "build",
            label: "构建 (Cargo)",
            status: PhaseStatus::Skipped,
            duration_ms: None,
            merged_into: None,
            note: Some("前置阶段失败，未执行构建".into()),
        },
    };

    let link_phase = TimingPhase {
        name: "link",
        label: "链接",
        status: PhaseStatus::Merged,
        duration_ms: None,
        merged_into: Some("build"),
        note: Some("与构建阶段合并计时：cargo build 内部调用链接器，无法独立拆出".into()),
    };

    let package_phase = TimingPhase {
        name: "package",
        label: "打包",
        status: PhaseStatus::Merged,
        duration_ms: None,
        merged_into: Some("flash"),
        note: Some("与烧录阶段合并计时：espflash flash 内部完成镜像打包与写入，无法独立拆出".into()),
    };

    let flash_phase = match (input.flash_ms, input.flash_failed) {
        (Some(ms), true) => TimingPhase {
            name: "flash",
            label: "烧录 (espflash)",
            status: PhaseStatus::Failed,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (Some(ms), false) => TimingPhase {
            name: "flash",
            label: "烧录 (espflash)",
            status: PhaseStatus::Measured,
            duration_ms: Some(ms),
            merged_into: None,
            note: None,
        },
        (None, _) => TimingPhase {
            name: "flash",
            label: "烧录 (espflash)",
            status: PhaseStatus::Skipped,
            duration_ms: None,
            merged_into: None,
            note: Some("前置阶段失败，未执行烧录".into()),
        },
    };

    let mut first_output_line = None;
    let mut overall_status = if input.cli_failed || input.build_failed || input.flash_failed {
        "error"
    } else {
        "ok"
    };

    let boot_phase = match input.boot {
        BootOutcome::Matched { duration_ms, line } => {
            first_output_line = Some(line);
            TimingPhase {
                name: "boot_to_first_output",
                label: "启动到首条输出",
                status: PhaseStatus::Measured,
                duration_ms: Some(duration_ms),
                merged_into: None,
                note: None,
            }
        }
        BootOutcome::Timeout { timeout_secs } => {
            if overall_status == "ok" {
                overall_status = "timeout";
            }
            TimingPhase {
                name: "boot_to_first_output",
                label: "启动到首条输出",
                status: PhaseStatus::Timeout,
                duration_ms: None,
                merged_into: None,
                note: Some(format!(
                    "等待 {timeout_secs}s 超时，未检测到首条应用输出（不补零）"
                )),
            }
        }
        BootOutcome::Unmeasured { reason } => {
            if overall_status == "ok" {
                overall_status = "error";
            }
            TimingPhase {
                name: "boot_to_first_output",
                label: "启动到首条输出",
                status: PhaseStatus::Unmeasured,
                duration_ms: None,
                merged_into: None,
                note: Some(format!("{reason}（不补零）")),
            }
        }
        BootOutcome::Skipped => TimingPhase {
            name: "boot_to_first_output",
            label: "启动到首条输出",
            status: PhaseStatus::Skipped,
            duration_ms: None,
            merged_into: None,
            note: Some("前置阶段失败，未启动串口监视".into()),
        },
    };

    RunTimingsReport {
        schema_version: 1,
        command: "run",
        status: overall_status,
        board: input.board,
        target: input.target,
        profile: input.profile,
        catcat: input.catcat,
        total_ms: input.total_ms,
        phases: vec![
            cli_phase,
            build_phase,
            link_phase,
            package_phase,
            flash_phase,
            boot_phase,
        ],
        first_output_line,
        error: input.error,
    }
}

pub fn format_human_report(report: &RunTimingsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "mio run --timings 报告 (status: {}, total: {} ms)",
        report.status, report.total_ms
    );
    for (idx, phase) in report.phases.iter().enumerate() {
        let num = idx + 1;
        match phase.status {
            PhaseStatus::Merged => {
                let target = phase.merged_into.unwrap_or("unknown");
                let note = phase.note.as_deref().unwrap_or("合并计时");
                let _ = writeln!(
                    out,
                    "  [{num}] {} ({}): merged -> {target} ({note})",
                    phase.label, phase.name
                );
            }
            PhaseStatus::Measured | PhaseStatus::Failed => {
                let ms = phase
                    .duration_ms
                    .map(|v| format!("{v} ms"))
                    .unwrap_or_else(|| "unmeasured".into());
                let _ = writeln!(
                    out,
                    "  [{num}] {} ({}): {ms} [{}]",
                    phase.label,
                    phase.name,
                    phase.status.as_str()
                );
            }
            PhaseStatus::Timeout | PhaseStatus::Unmeasured | PhaseStatus::Skipped => {
                let note = phase.note.as_deref().unwrap_or("");
                if note.is_empty() {
                    let _ = writeln!(
                        out,
                        "  [{num}] {} ({}): {}",
                        phase.label,
                        phase.name,
                        phase.status.as_str()
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "  [{num}] {} ({}): {} ({note})",
                        phase.label,
                        phase.name,
                        phase.status.as_str()
                    );
                }
            }
        }
    }
    if let Some(line) = &report.first_output_line {
        let _ = writeln!(out, "  首条应用输出: {line}");
    }
    if let Some(err) = &report.error {
        let _ = writeln!(out, "  错误: {err}");
    }
    out
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn is_monitor_boilerplate(raw_line: &str) -> bool {
    let cleaned = strip_ansi(raw_line);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "Serial port:",
        "Connecting",
        "Chip type:",
        "Crystal frequency:",
        "Features:",
        "MAC address:",
        "Commands:",
        "Ctrl+R",
        "Ctrl+C",
        "[INFO]",
        "[WARN]",
        "App/part",
        "ESP-ROM:",
        "Build:",
        "rst:0x",
        "boot:0x",
        "SPIWP:",
        "mode:",
        "load:0x",
        "entry 0x",
        "waiting for download",
    ];
    PREFIXES.iter().any(|p| trimmed.starts_with(p))
}

pub fn matches_first_output(raw_line: &str, expect: Option<&str>) -> bool {
    let cleaned = strip_ansi(raw_line);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return false;
    }
    match expect {
        Some(pattern) => trimmed.contains(pattern),
        None => !is_monitor_boilerplate(trimmed),
    }
}

pub fn wait_for_first_output(
    cmd: &mut Command,
    timeout: Duration,
    expect: Option<&str>,
    echo_stdout: bool,
) -> BootOutcome {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return BootOutcome::Unmeasured {
                reason: format!("无法启动串口监视器：{e}"),
            };
        }
    };

    let (tx, rx) = mpsc::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        let tx_out = tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx_out.send(line).is_err() {
                    break;
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if echo_stdout {
                    eprintln!("{line}");
                }
            }
        });
    }
    drop(tx);

    let deadline = start + timeout;
    loop {
        let now = Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return BootOutcome::Timeout {
                timeout_secs: timeout.as_secs(),
            };
        }
        let remaining = deadline.saturating_duration_since(now);
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                if echo_stdout {
                    println!("{line}");
                }
                if matches_first_output(&line, expect) {
                    let duration_ms = start.elapsed().as_millis() as u64;
                    let cleaned = strip_ansi(&line).trim().to_owned();
                    let _ = child.kill();
                    let _ = child.wait();
                    return BootOutcome::Matched {
                        duration_ms,
                        line: cleaned,
                    };
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = child.kill();
                let _ = child.wait();
                return BootOutcome::Timeout {
                    timeout_secs: timeout.as_secs(),
                };
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = child.wait();
                let reason = match status {
                    Ok(s) if !s.success() => format!("串口监视器异常退出（{s}），未收到首条应用输出"),
                    _ => "串口监视器退出前未收到首条应用输出".to_owned(),
                };
                return BootOutcome::Unmeasured { reason };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_phases_are_explicit_and_never_fake_durations() {
        let report = build_report(TimingsInput {
            board: Some("esp32-c3-devkitm-1".into()),
            target: "riscv32imc-unknown-none-elf",
            profile: "dev",
            catcat: false,
            total_ms: 900,
            cli_ms: Some(5),
            cli_failed: false,
            build_ms: Some(400),
            build_failed: false,
            flash_ms: Some(300),
            flash_failed: false,
            boot: BootOutcome::Matched {
                duration_ms: 195,
                line: "Hello from RavomIO!".into(),
            },
            error: None,
        });

        assert_eq!(report.status, "ok");
        let link = report.phases.iter().find(|p| p.name == "link").unwrap();
        assert_eq!(link.status, PhaseStatus::Merged);
        assert_eq!(link.duration_ms, None);
        assert_eq!(link.merged_into, Some("build"));

        let package = report.phases.iter().find(|p| p.name == "package").unwrap();
        assert_eq!(package.status, PhaseStatus::Merged);
        assert_eq!(package.duration_ms, None);
        assert_eq!(package.merged_into, Some("flash"));

        let json = serde_json::to_value(&report).unwrap();
        let link_json = json["phases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "link")
            .unwrap();
        assert!(link_json.get("duration_ms").is_none());
        assert_eq!(link_json["merged_into"], "build");
    }

    #[test]
    fn timeout_is_never_reported_as_zero_duration() {
        let report = build_report(TimingsInput {
            board: Some("esp32-c3-devkitm-1".into()),
            target: "riscv32imc-unknown-none-elf",
            profile: "dev",
            catcat: false,
            total_ms: 1500,
            cli_ms: Some(4),
            cli_failed: false,
            build_ms: Some(300),
            build_failed: false,
            flash_ms: Some(196),
            flash_failed: false,
            boot: BootOutcome::Timeout { timeout_secs: 1 },
            error: Some("等待首条应用输出超时".into()),
        });

        assert_eq!(report.status, "timeout");
        let boot = report
            .phases
            .iter()
            .find(|p| p.name == "boot_to_first_output")
            .unwrap();
        assert_eq!(boot.status, PhaseStatus::Timeout);
        assert_eq!(boot.duration_ms, None);

        let text = format_human_report(&report);
        assert!(text.contains("timeout"));
        assert!(text.contains("不补零"));
        assert!(!text.contains("boot_to_first_output): 0 ms"));
    }

    #[test]
    fn boilerplate_filter_and_expect_matching_work() {
        assert!(is_monitor_boilerplate(""));
        assert!(is_monitor_boilerplate("\x1b[32m[INFO]\x1b[0m Serial port: /dev/ttyUSB0"));
        assert!(is_monitor_boilerplate("ESP-ROM:esp32c3-api1-20210207"));
        assert!(is_monitor_boilerplate("rst:0x15 (USB_UART_CHIP_RESET),boot:0x8"));
        assert!(is_monitor_boilerplate("entry 0x403ce000"));

        assert!(!is_monitor_boilerplate("Hello from RavomIO!"));
        assert!(matches_first_output("\x1b[0mHello from RavomIO!\r", None));
        assert!(!matches_first_output("Hello from RavomIO!", Some("Progress:")));
        assert!(matches_first_output("Progress: 0 / 100", Some("Progress:")));
    }
}
