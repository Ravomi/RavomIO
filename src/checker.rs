use crate::model::{
    CheckFinding, CheckReport, DiffReport, PinConnection, PinDiffEntry, SchematicSnapshot, Severity,
};
use std::collections::BTreeMap;

/// Return the datasheet maximum SYSCLK (MHz) for well-known MCU families.
fn max_sysclk_mhz(family: &str) -> Option<u32> {
    match family.to_ascii_lowercase().as_str() {
        "stm32f1" => Some(72),
        "stm32f4" => Some(168),
        "stm32c5" => Some(144),
        "gd32f1" => Some(108),
        "esp32s3" => Some(240),
        "esp32c3" => Some(160),
        _ => None,
    }
}

/// Run static MCU pinout, debug-interface, and clock checks on a schematic snapshot.
pub fn check_snapshot(snapshot: &SchematicSnapshot) -> CheckReport {
    let mut findings = Vec::new();

    // 1. Detect duplicate pin assignments across distinct peripheral signals.
    let mut by_pin: BTreeMap<String, Vec<&PinConnection>> = BTreeMap::new();
    for conn in &snapshot.connections {
        by_pin
            .entry(conn.pin.trim().to_ascii_uppercase())
            .or_default()
            .push(conn);
    }

    for (pin, entries) in &by_pin {
        if entries.len() > 1 {
            let signals: Vec<String> = entries
                .iter()
                .map(|c| format!("{} (net `{}`)", c.signal, c.net))
                .collect();
            findings.push(CheckFinding {
                severity: Severity::Error,
                code: "E001_PIN_CONFLICT".to_string(),
                pin: Some(pin.clone()),
                message: format!(
                    "Pin {pin} is claimed by multiple signals: {}",
                    signals.join(", ")
                ),
            });
        }
    }

    // 2. Check target SYSCLK against MCU family ceiling.
    if let (Some(target_mhz), Some(limit_mhz)) = (
        snapshot.mcu.target_sysclk_mhz,
        max_sysclk_mhz(&snapshot.mcu.family),
    ) {
        if target_mhz > limit_mhz {
            findings.push(CheckFinding {
                severity: Severity::Error,
                code: "E002_SYSCLK_OVERCLOCK".to_string(),
                pin: None,
                message: format!(
                    "Target SYSCLK {} MHz exceeds {} family limit ({} MHz)",
                    target_mhz, snapshot.mcu.family, limit_mhz
                ),
            });
        }
    }

    // 3. Warn if STM32/GD32 design omits SWDIO or SWCLK debug pins.
    let fam = snapshot.mcu.family.to_ascii_lowercase();
    if fam.starts_with("stm32") || fam.starts_with("gd32") {
        let has_swdio = snapshot
            .connections
            .iter()
            .any(|c| c.signal.eq_ignore_ascii_case("SWDIO"));
        let has_swclk = snapshot
            .connections
            .iter()
            .any(|c| c.signal.eq_ignore_ascii_case("SWCLK"));
        if !has_swdio || !has_swclk {
            findings.push(CheckFinding {
                severity: Severity::Warning,
                code: "W001_MISSING_SWD".to_string(),
                pin: None,
                message: "SWD debug pins (SWDIO/SWCLK) are incomplete; flashing/debugging may require BOOT0 UART recovery.".to_string(),
            });
        }
    }

    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warnings = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();

    CheckReport {
        project: snapshot.project.clone(),
        mcu: snapshot.mcu.part.clone(),
        passed: errors == 0,
        errors,
        warnings,
        findings,
    }
}

/// Compare two schematic snapshots and report added, removed, or remapped peripheral signals.
pub fn diff_snapshots(before: &SchematicSnapshot, after: &SchematicSnapshot) -> DiffReport {
    let mut before_map: BTreeMap<&str, &PinConnection> = BTreeMap::new();
    for conn in &before.connections {
        before_map.insert(conn.signal.as_str(), conn);
    }
    let mut after_map: BTreeMap<&str, &PinConnection> = BTreeMap::new();
    for conn in &after.connections {
        after_map.insert(conn.signal.as_str(), conn);
    }

    let mut changes = Vec::new();
    for (sig, old_c) in &before_map {
        match after_map.get(sig) {
            None => changes.push(PinDiffEntry {
                kind: "removed".to_string(),
                signal: (*sig).to_string(),
                old_pin: Some(old_c.pin.clone()),
                new_pin: None,
                old_net: Some(old_c.net.clone()),
                new_net: None,
            }),
            Some(new_c) if new_c.pin != old_c.pin || new_c.net != old_c.net => {
                changes.push(PinDiffEntry {
                    kind: "remapped".to_string(),
                    signal: (*sig).to_string(),
                    old_pin: Some(old_c.pin.clone()),
                    new_pin: Some(new_c.pin.clone()),
                    old_net: Some(old_c.net.clone()),
                    new_net: Some(new_c.net.clone()),
                });
            }
            Some(_) => {}
        }
    }

    for (sig, new_c) in &after_map {
        if !before_map.contains_key(sig) {
            changes.push(PinDiffEntry {
                kind: "added".to_string(),
                signal: (*sig).to_string(),
                old_pin: None,
                new_pin: Some(new_c.pin.clone()),
                old_net: None,
                new_net: Some(new_c.net.clone()),
            });
        }
    }

    DiffReport {
        before_project: before.project.clone(),
        after_project: after.project.clone(),
        mcu_changed: before.mcu.part != after.mcu.part,
        changes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::McuInfo;

    fn sample_mcu() -> McuInfo {
        McuInfo {
            designator: "U1".to_string(),
            part: "STM32F103C8T6".to_string(),
            package: "LQFP-48".to_string(),
            family: "stm32f1".to_string(),
            target_sysclk_mhz: Some(72),
        }
    }

    #[test]
    fn detects_duplicate_pin_conflict_and_overclock() {
        let mut mcu = sample_mcu();
        mcu.target_sysclk_mhz = Some(96);
        let snap = SchematicSnapshot {
            project: "demo".to_string(),
            revision: "rev-a".to_string(),
            mcu,
            connections: vec![
                PinConnection {
                    pin: "PA9".to_string(),
                    net: "USART1_TX".to_string(),
                    signal: "USART1_TX".to_string(),
                    peer: Some("U2:CH340C".to_string()),
                },
                PinConnection {
                    pin: "PA9".to_string(),
                    net: "MOTOR_PWM".to_string(),
                    signal: "TIM1_CH2".to_string(),
                    peer: Some("J3:ESC".to_string()),
                },
            ],
        };

        let report = check_snapshot(&snap);
        assert!(!report.passed);
        assert_eq!(report.errors, 2);
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "E001_PIN_CONFLICT"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "E002_SYSCLK_OVERCLOCK"));
        assert!(report.findings.iter().any(|f| f.code == "W001_MISSING_SWD"));
    }

    #[test]
    fn diff_tracks_remapped_and_added_signals() {
        let before = SchematicSnapshot {
            project: "demo".to_string(),
            revision: "rev-a".to_string(),
            mcu: sample_mcu(),
            connections: vec![PinConnection {
                pin: "PA9".to_string(),
                net: "MOTOR_PWM".to_string(),
                signal: "TIM1_CH2".to_string(),
                peer: None,
            }],
        };
        let after = SchematicSnapshot {
            project: "demo".to_string(),
            revision: "rev-b".to_string(),
            mcu: sample_mcu(),
            connections: vec![
                PinConnection {
                    pin: "PA8".to_string(),
                    net: "MOTOR_PWM".to_string(),
                    signal: "TIM1_CH2".to_string(),
                    peer: None,
                },
                PinConnection {
                    pin: "PA13".to_string(),
                    net: "SWDIO".to_string(),
                    signal: "SWDIO".to_string(),
                    peer: None,
                },
            ],
        };

        let diff = diff_snapshots(&before, &after);
        assert!(!diff.mcu_changed);
        assert_eq!(diff.changes.len(), 2);
        assert!(diff.changes.iter().any(|c| c.kind == "remapped"
            && c.signal == "TIM1_CH2"
            && c.new_pin.as_deref() == Some("PA8")));
        assert!(diff
            .changes
            .iter()
            .any(|c| c.kind == "added" && c.signal == "SWDIO"));
    }
}
