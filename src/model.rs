use serde::{Deserialize, Serialize};

/// Normalized schematic snapshot extracted from an EasyEDA Pro `.eprj3` project or CLI export.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchematicSnapshot {
    /// Human-readable project name.
    pub project: String,
    /// Optional hardware revision label (e.g. `"rev-a"`, `"rev-b"`).
    #[serde(default)]
    pub revision: String,
    /// Primary MCU component identified in the schematic.
    pub mcu: McuInfo,
    /// List of signal connections attached to MCU pins.
    pub connections: Vec<PinConnection>,
}

/// Primary microcontroller metadata extracted from the schematic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McuInfo {
    /// Schematic designator (e.g. `"U1"`).
    pub designator: String,
    /// Part number (e.g. `"STM32F103C8T6"`, `"ESP32-S3-WROOM-1"`).
    pub part: String,
    /// IC package name (e.g. `"LQFP-48"`).
    pub package: String,
    /// MCU family identifier used for rule lookup (e.g. `"stm32f1"`, `"esp32s3"`).
    pub family: String,
    /// Optional target system clock in MHz.
    #[serde(default)]
    pub target_sysclk_mhz: Option<u32>,
}

/// One electrical net connection attached to an MCU pin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinConnection {
    /// Logical MCU pin name (e.g. `"PA9"`, `"GPIO43"`).
    pub pin: String,
    /// Schematic net name (e.g. `"USART1_TX"`, `"GPS_TX"`).
    pub net: String,
    /// Peripheral signal role (e.g. `"USART1_TX"`, `"TIM1_CH2"`, `"SWDIO"`, `"HSE_IN"`).
    pub signal: String,
    /// Optional peer component connected on the same net (e.g. `"U2:CH340C"`, `"Y1:8MHz"`).
    #[serde(default)]
    pub peer: Option<String>,
}

/// Severity level for a static schematic-to-firmware check finding.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// One diagnostic finding emitted by the static MCU pin/clock checker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckFinding {
    pub severity: Severity,
    pub code: String,
    pub pin: Option<String>,
    pub message: String,
}

/// Full result of running `ravomio check`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckReport {
    pub project: String,
    pub mcu: String,
    pub passed: bool,
    pub errors: usize,
    pub warnings: usize,
    pub findings: Vec<CheckFinding>,
}

/// One hardware revision change detected between two schematic snapshots.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinDiffEntry {
    pub kind: String,
    pub signal: String,
    pub old_pin: Option<String>,
    pub new_pin: Option<String>,
    pub old_net: Option<String>,
    pub new_net: Option<String>,
}

/// Revision diff summary returned by `ravomio diff`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffReport {
    pub before_project: String,
    pub after_project: String,
    pub mcu_changed: bool,
    pub changes: Vec<PinDiffEntry>,
}
