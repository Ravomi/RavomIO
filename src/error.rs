use std::path::PathBuf;
use thiserror::Error;

/// Top-level error type for RavomIO CLI and MCP operations.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported input file '{0}': expected `.json` snapshot (or `.eprj3` once schema adapter is linked)")]
    UnsupportedInput(PathBuf),
    #[error("invalid schematic snapshot: {0}")]
    InvalidSnapshot(String),
    #[error("chip pack error: {0}")]
    ChipPack(String),
    #[error("memory budget exceeded: {0}")]
    MemoryBudgetExceeded(String),
    #[error("serial port error on '{0}': {1}")]
    SerialPort(String, String),
    #[error("unsupported reset strategy '{0}': expected `esp-usb-jtag` or `esptool-classic`")]
    UnsupportedResetStrategy(String),
    #[error("flash planning error: {0}")]
    FlashPlan(String),
    #[error("command execution failed: {0}")]
    CommandFailed(String),
}

/// Convenience result alias used across RavomIO.
pub type Result<T> = std::result::Result<T, AppError>;
