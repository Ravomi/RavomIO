//! Serial device discovery, safe MCU reset sequences, resilient raw-byte sampling,
//! live ELF backtrace symbol decoding, and structured bench evidence (`evidence.json`) export.

use crate::error::{AppError, Result};
use crate::size::SymbolResolver;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::str::FromStr;
use std::thread;
use std::time::{Duration, Instant};

const MAX_SERIAL_LINE_BYTES: usize = 8192;

/// Hardware serial reset sequence for resetting a connected microcontroller cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResetStrategy {
    /// ESP32-C3/S3/C6 built-in USB-Serial/JTAG bridge: keeps DTR low while pulsing RTS
    /// so the chip resets into normal boot without entering ROM download mode.
    EspUsbJtag,
    /// Classic USB-UART auto-reset circuit (`esptool` style: `DTR=false, RTS=true` -> `RTS=false`).
    EsptoolClassic,
}

impl ResetStrategy {
    /// Parse a reset strategy identifier (`"esp-usb-jtag"` or `"esptool-classic"`).
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "esp-usb-jtag" => Ok(Self::EspUsbJtag),
            "esptool-classic" => Ok(Self::EsptoolClassic),
            other => Err(AppError::UnsupportedResetStrategy(other.to_string())),
        }
    }
}

impl FromStr for ResetStrategy {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Format a serial port open failure with actionable diagnostics for common OS/USB issues.
pub fn format_serial_open_error(port_name: &str, err: &serialport::Error) -> String {
    let base = err.to_string();
    let lower = base.to_ascii_lowercase();
    let hint = match err.kind() {
        serialport::ErrorKind::Io(io::ErrorKind::PermissionDenied) => Some(
            "check that no other monitor holds this port and your user is in the `dialout`/`uucp` group",
        ),
        serialport::ErrorKind::Io(io::ErrorKind::NotFound) | serialport::ErrorKind::NoDevice => {
            Some("device may have disconnected or re-enumerated after reset; run `mio device list`")
        }
        _ if lower.contains("busy")
            || lower.contains("in use")
            || lower.contains("access is denied") =>
        {
            Some("port appears busy; close other serial terminals or monitor sessions")
        }
        _ => None,
    };
    match hint {
        Some(h) => format!("{base} (hint: {h}; port: {port_name})"),
        None => base,
    }
}

fn map_serial_err(port_name: &str, err: impl std::fmt::Display) -> AppError {
    AppError::SerialPort(port_name.to_string(), err.to_string())
}

fn map_serial_open_err(port_name: &str, err: &serialport::Error) -> AppError {
    AppError::SerialPort(
        port_name.to_string(),
        format_serial_open_error(port_name, err),
    )
}

/// Reset a connected microcontroller via serial DTR/RTS control lines using `strategy`.
pub fn reset_serial_port(
    port: &mut dyn serialport::SerialPort,
    strategy: ResetStrategy,
) -> Result<()> {
    let port_name = port.name().unwrap_or_else(|| "<serial>".to_string());
    match strategy {
        ResetStrategy::EspUsbJtag => {
            port.write_data_terminal_ready(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
            port.write_request_to_send(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
            thread::sleep(Duration::from_millis(50));
            port.write_data_terminal_ready(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
            port.write_request_to_send(true)
                .map_err(|e| map_serial_err(&port_name, e))?;
            thread::sleep(Duration::from_millis(50));
            port.write_request_to_send(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
        }
        ResetStrategy::EsptoolClassic => {
            port.write_data_terminal_ready(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
            port.write_request_to_send(true)
                .map_err(|e| map_serial_err(&port_name, e))?;
            thread::sleep(Duration::from_millis(50));
            port.write_request_to_send(false)
                .map_err(|e| map_serial_err(&port_name, e))?;
        }
    }
    Ok(())
}

/// A serial port detected on the host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SerialPortEntry {
    pub path: String,
    /// Human-readable description (`USB 303a:1001 Espressif ...`).
    pub description: String,
}

/// Discover serial ports (USB CDC/ACM, USB-UART bridges, PCI, Bluetooth) on Linux/macOS/Windows.
pub fn list_serial_port_details() -> Vec<SerialPortEntry> {
    let mut ports: Vec<SerialPortEntry> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            let description = match p.port_type {
                serialport::SerialPortType::UsbPort(usb) => format!(
                    "USB {:04x}:{:04x} {} {}",
                    usb.vid,
                    usb.pid,
                    usb.manufacturer.unwrap_or_default(),
                    usb.product.unwrap_or_default()
                )
                .trim()
                .to_string(),
                serialport::SerialPortType::PciPort => "PCI".to_string(),
                serialport::SerialPortType::BluetoothPort => "Bluetooth".to_string(),
                serialport::SerialPortType::Unknown => return None,
            };
            Some(SerialPortEntry {
                path: p.port_name,
                description,
            })
        })
        .collect();
    ports.sort_by(|a, b| a.path.cmp(&b.path));
    ports.dedup_by(|a, b| a.path == b.path);
    ports
}

fn port_device_family(path: &str) -> Option<&'static str> {
    if path.contains("ttyACM") {
        Some("ttyACM")
    } else if path.contains("ttyUSB") {
        Some("ttyUSB")
    } else if path.contains("usbmodem") {
        Some("usbmodem")
    } else if path.contains("usbserial") {
        Some("usbserial")
    } else {
        None
    }
}

/// Choose the serial port path to reopen after reset/flash, tracking a uniquely re-enumerated
/// USB device in the same OS device family if `preferred` disappeared.
pub fn select_reopened_port(
    preferred: &str,
    current_ports: &[SerialPortEntry],
    explicit_port: bool,
) -> String {
    if current_ports.iter().any(|p| p.path == preferred) {
        return preferred.to_string();
    }
    if let Some(family) = port_device_family(preferred) {
        let same_family: Vec<&SerialPortEntry> = current_ports
            .iter()
            .filter(|p| port_device_family(&p.path) == Some(family))
            .collect();
        if same_family.len() == 1 {
            return same_family[0].path.clone();
        }
    }
    if !explicit_port {
        let usb_ports: Vec<&SerialPortEntry> = current_ports
            .iter()
            .filter(|p| p.description.starts_with("USB") || port_device_family(&p.path).is_some())
            .collect();
        if usb_ports.len() == 1 {
            return usb_ports[0].path.clone();
        }
    }
    preferred.to_string()
}

/// Sample bounded UTF-8-lossy lines from any `Read` stream, tolerating non-UTF-8 reset garbage,
/// `Interrupted` reads, partial trailing lines, and oversized binary bursts.
pub fn sample_lines_from_reader<R: Read + ?Sized>(
    reader: &mut R,
    duration_ms: u64,
    max_lines: usize,
    until_pattern: Option<&str>,
) -> (Vec<String>, bool) {
    let deadline = Instant::now() + Duration::from_millis(duration_ms.min(15_000));
    let cap = max_lines.min(500);
    let mut lines = Vec::new();
    let mut matched = false;
    let mut raw_buf = Vec::new();
    let mut chunk = [0u8; 512];

    while Instant::now() < deadline && lines.len() < cap && !matched {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                for &b in &chunk[..n] {
                    if b == b'\n' {
                        let line = String::from_utf8_lossy(&raw_buf)
                            .trim_end_matches(&['\r', '\n'][..])
                            .to_string();
                        raw_buf.clear();
                        if let Some(pat) = until_pattern {
                            if line.contains(pat) {
                                matched = true;
                            }
                        }
                        lines.push(line);
                        if matched || lines.len() >= cap {
                            break;
                        }
                    } else if raw_buf.len() < MAX_SERIAL_LINE_BYTES {
                        raw_buf.push(b);
                    }
                }
            }
            Err(e)
                if e.kind() == io::ErrorKind::TimedOut
                    || e.kind() == io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(_) => break,
        }
    }

    if !matched && lines.len() < cap && !raw_buf.is_empty() {
        let trailing = String::from_utf8_lossy(&raw_buf)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        if !trailing.is_empty() {
            if let Some(pat) = until_pattern {
                if trailing.contains(pat) {
                    matched = true;
                }
            }
            lines.push(trailing);
        }
    }

    (lines, matched)
}

/// Interleave live ELF symbol annotations right after any captured line containing resolvable code addresses.
pub fn annotate_lines_with_symbols(lines: &[String], decoder: &SymbolResolver) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        out.push(line.clone());
        out.extend(decoder.format_decoded_annotations(line));
    }
    out
}

/// Execute a single-handle serial reset, boot capture, and optional command/response roundtrip.
pub fn sample_serial_session(
    port_name: &str,
    baud: u32,
    reset: Option<ResetStrategy>,
    duration_ms: u64,
    commands: &[String],
    until_pattern: Option<&str>,
) -> Result<(Vec<String>, bool)> {
    let mut port = serialport::new(port_name, baud)
        .timeout(Duration::from_millis(50))
        .open()
        .map_err(|err| map_serial_open_err(port_name, &err))?;

    if let Some(strategy) = reset {
        let _ = port.clear(serialport::ClearBuffer::Input);
        reset_serial_port(port.as_mut(), strategy)?;
    }

    if commands.is_empty() {
        return Ok(sample_lines_from_reader(
            port.as_mut(),
            duration_ms,
            200,
            until_pattern,
        ));
    }

    let boot_wait = (duration_ms / 2).max(200);
    let per_cmd_wait = (duration_ms / (commands.len() as u64 * 2)).max(150);
    let (mut all_lines, mut matched) =
        sample_lines_from_reader(port.as_mut(), boot_wait, 120, until_pattern);

    for cmd in commands {
        if matched {
            break;
        }
        let payload = if cmd.ends_with('\n') {
            cmd.clone()
        } else {
            format!("{cmd}\n")
        };
        port.write_all(payload.as_bytes())
            .map_err(|e| map_serial_err(port_name, e))?;
        port.flush().map_err(|e| map_serial_err(port_name, e))?;
        let (resp, hit) = sample_lines_from_reader(port.as_mut(), per_cmd_wait, 80, until_pattern);
        all_lines.extend(resp);
        matched |= hit;
    }

    Ok((all_lines, matched))
}

/// Token/byte savings summary produced by `rtk`-style serial/log deduplication.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompressionStats {
    pub raw_lines: usize,
    pub kept_lines: usize,
    pub raw_bytes: usize,
    pub compact_bytes: usize,
    pub saved_pct: f64,
}

fn is_critical_log_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "error",
        "warn",
        "fault",
        "panic",
        "backtrace",
        "nack",
        "timeout",
        "download",
        "brownout",
        "wdt",
        "watchdog",
        "assert",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// Deduplicate noisy serial/compiler logs in `rtk` style: folds consecutive and repeated
/// non-critical lines into `[xN] <line>` while preserving all fault/error/warning lines verbatim.
pub fn compress_serial_lines(lines: &[String]) -> (Vec<String>, CompressionStats) {
    use std::collections::HashMap;

    let raw_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
    let mut out: Vec<String> = Vec::new();
    let mut seen_non_critical: HashMap<&str, usize> = HashMap::new();
    let mut counts: Vec<(String, usize, bool)> = Vec::new();

    for line in lines {
        let critical = is_critical_log_line(line);
        if critical {
            counts.push((line.clone(), 1, true));
            continue;
        }
        if let Some(last) = counts.last_mut() {
            if !last.2 && last.0 == *line {
                last.1 += 1;
                continue;
            }
        }
        if let Some(&idx) = seen_non_critical.get(line.as_str()) {
            counts[idx].1 += 1;
        } else {
            let idx = counts.len();
            seen_non_critical.insert(line.as_str(), idx);
            counts.push((line.clone(), 1, false));
        }
    }

    for (text, count, critical) in counts {
        if !critical && count > 1 {
            out.push(format!("[x{count}] {text}"));
        } else {
            out.push(text);
        }
    }

    let compact_bytes: usize = out.iter().map(|l| l.len() + 1).sum();
    let saved_pct = if raw_bytes > 0 && compact_bytes < raw_bytes {
        ((raw_bytes - compact_bytes) as f64 / raw_bytes as f64) * 100.0
    } else {
        0.0
    };
    let stats = CompressionStats {
        raw_lines: lines.len(),
        kept_lines: out.len(),
        raw_bytes,
        compact_bytes,
        saved_pct: (saved_pct * 10.0).round() / 10.0,
    };
    (out, stats)
}

/// Structured symptom detected from real-board serial/debug telemetry, used to drive `mio eco`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchSymptom {
    pub code: String,
    pub summary: String,
    pub evidence_line: String,
}

/// Structured bench debugging evidence (`evidence.json`) linking physical board observations to ECO.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BenchEvidence {
    pub port: String,
    pub baud: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcu: Option<String>,
    pub reset: Option<ResetStrategy>,
    pub matched_pattern: bool,
    pub captured_lines: Vec<String>,
    pub decoded_backtraces: Vec<String>,
    pub symptoms: Vec<BenchSymptom>,
    /// Optional external physical measurement: measured ADC noise standard deviation (mV).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adc_noise_mv: Option<f32>,
    /// Optional `rtk`-style log compression stats for captured serial lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<CompressionStats>,
}

/// Extract structured hardware/firmware symptoms from captured serial lines and decoded backtraces.
pub fn build_bench_evidence(
    port: &str,
    baud: u32,
    mcu: Option<String>,
    reset: Option<ResetStrategy>,
    lines: Vec<String>,
    matched_pattern: bool,
    decoder: Option<&SymbolResolver>,
) -> BenchEvidence {
    let mut decoded_backtraces = Vec::new();
    let mut symptoms = Vec::new();

    for line in &lines {
        if let Some(resolver) = decoder {
            let anns = resolver.format_decoded_annotations(line);
            if !anns.is_empty() {
                decoded_backtraces.extend(anns);
            }
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("waiting for download") || lower.contains("download(usb") {
            symptoms.push(BenchSymptom {
                code: "SYM_BOOT_DOWNLOAD_MODE".to_string(),
                summary: "MCU entered ROM download mode unexpectedly; check strapping/BOOT0 pin pull-ups or DTR/RTS circuit.".to_string(),
                evidence_line: line.clone(),
            });
        } else if lower.contains("i2c")
            && (lower.contains("nack") || lower.contains("timeout") || lower.contains("not found"))
        {
            symptoms.push(BenchSymptom {
                code: "SYM_I2C_BUS_ERROR".to_string(),
                summary: "I2C communication failed (NACK/timeout); check SDA/SCL pull-up resistors (2.2k-4.7k) and pin swap.".to_string(),
                evidence_line: line.clone(),
            });
        } else if lower.contains("hardfault")
            || lower.contains("guru meditation")
            || lower.contains("backtrace:")
            || lower.contains("panic")
        {
            symptoms.push(BenchSymptom {
                code: "SYM_FIRMWARE_CRASH".to_string(),
                summary: "Runtime crash or exception captured on target MCU.".to_string(),
                evidence_line: line.clone(),
            });
        } else if lower.contains("wdt") || lower.contains("watchdog") || lower.contains("brownout")
        {
            symptoms.push(BenchSymptom {
                code: "SYM_POWER_OR_WDT_RESET".to_string(),
                summary: "Watchdog or brownout reset detected; check power rail decoupling and reset supervisor.".to_string(),
                evidence_line: line.clone(),
            });
        }
    }

    let (compact_lines, compression) = compress_serial_lines(&lines);

    BenchEvidence {
        port: port.to_string(),
        baud,
        mcu,
        reset,
        matched_pattern,
        captured_lines: compact_lines,
        decoded_backtraces,
        symptoms,
        adc_noise_mv: None,
        compression: Some(compression),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FlakyReader {
        chunks: Vec<io::Result<Vec<u8>>>,
        idx: usize,
    }

    impl Read for FlakyReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.idx >= self.chunks.len() {
                return Ok(0);
            }
            let item = std::mem::replace(&mut self.chunks[self.idx], Ok(Vec::new()));
            self.idx += 1;
            match item {
                Ok(data) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
                Err(e) => Err(e),
            }
        }
    }

    #[test]
    fn sample_lines_tolerates_non_utf8_interrupted_and_partial_lines() {
        let mut reader = FlakyReader {
            chunks: vec![
                Ok(b"\xff\xfeBOOT\r\n".to_vec()),
                Err(io::Error::new(io::ErrorKind::Interrupted, "EINTR")),
                Ok(b"STATUS: READY".to_vec()),
            ],
            idx: 0,
        };
        let (lines, matched) = sample_lines_from_reader(&mut reader, 1_000, 10, Some("READY"));
        assert!(matched);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("BOOT"));
        assert_eq!(lines[1], "STATUS: READY");
    }

    #[test]
    fn builds_structured_bench_evidence_from_symptoms() {
        let ev = build_bench_evidence(
            "/dev/ttyACM0",
            115_200,
            Some("ESP32-S3".to_string()),
            Some(ResetStrategy::EspUsbJtag),
            vec![
                "ESP-ROM:esp32s3-20210327".to_string(),
                "boot:0x0 (DOWNLOAD(USB/UART0)) waiting for download".to_string(),
                "E (120) i2c: I2C NACK on 0x68".to_string(),
            ],
            false,
            None,
        );
        assert!(ev
            .symptoms
            .iter()
            .any(|s| s.code == "SYM_BOOT_DOWNLOAD_MODE"));
        assert!(ev.symptoms.iter().any(|s| s.code == "SYM_I2C_BUS_ERROR"));
    }

    #[test]
    fn select_reopened_port_tracks_unique_reenumeration_safely() {
        let acm1 = SerialPortEntry {
            path: "/dev/ttyACM1".to_string(),
            description: "USB 303a:1001 Espressif".to_string(),
        };
        let acm2 = SerialPortEntry {
            path: "/dev/ttyACM2".to_string(),
            description: "USB 0483:5740 STMicroelectronics".to_string(),
        };
        assert_eq!(
            select_reopened_port("/dev/ttyACM0", std::slice::from_ref(&acm1), true),
            "/dev/ttyACM1"
        );
        assert_eq!(
            select_reopened_port("/dev/ttyACM0", &[acm1, acm2], true),
            "/dev/ttyACM0"
        );
    }

    #[test]
    fn compress_serial_lines_folds_spam_and_preserves_faults() {
        let mut raw = Vec::new();
        for _ in 0..100 {
            raw.push("INFO loop tick ok".to_string());
        }
        raw.push("ERROR: HardFault at 0x08001234".to_string());
        for _ in 0..50 {
            raw.push("INFO loop tick ok".to_string());
        }
        let (compact, stats) = compress_serial_lines(&raw);
        assert_eq!(stats.raw_lines, 151);
        assert_eq!(stats.kept_lines, 2);
        assert!(stats.saved_pct > 90.0);
        assert_eq!(compact[0], "[x150] INFO loop tick ok");
        assert_eq!(compact[1], "ERROR: HardFault at 0x08001234");
    }
}
