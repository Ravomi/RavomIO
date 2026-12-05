use crate::error::{AppError, Result};
use crate::model::SchematicSnapshot;
use std::fs;
use std::path::Path;

/// Load a normalized [`SchematicSnapshot`] from disk.
///
/// Day-1 supports normalized JSON netlist snapshots. Direct `.eprj3` archive unpacking and
/// EasyEDA Pro CLI invocation will be plugged into this entry point once the official
/// `.eprj3` schema documentation is integrated.
pub fn load_snapshot(path: &Path) -> Result<SchematicSnapshot> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);

    match ext.as_deref() {
        Some("json") => {
            let text = fs::read_to_string(path)?;
            let snapshot: SchematicSnapshot = serde_json::from_str(&text)?;
            if snapshot.mcu.part.trim().is_empty() {
                return Err(AppError::InvalidSnapshot(
                    "mcu.part must not be empty".to_string(),
                ));
            }
            Ok(snapshot)
        }
        _ => Err(AppError::UnsupportedInput(path.to_path_buf())),
    }
}
