use crate::chip_cfg::{
    evaluate_clock, find_pins_for_signal, resolve_chip_spec, solve_clock_for_target,
    ChipPinoutSpec, PinDef, PinRole, PinoutProvenance,
};
use crate::model::{
    CheckFinding, CheckReport, ClockDomainSummary, ClockPlanSummary, DiffReport, PinConnection,
    PinDiffEntry, RuleProvenance, SchematicSnapshot, Severity,
};
use std::collections::BTreeMap;

/// Find a physical pin on `spec` matching `pin_name` (exact or prefix before `-`, case-insensitive).
fn find_pin<'a>(spec: &'a ChipPinoutSpec, pin_name: &str) -> Option<&'a PinDef> {
    let needle = pin_name.trim().to_ascii_uppercase();
    spec.pins.iter().find(|p| {
        let upper = p.name.to_ascii_uppercase();
        upper == needle || upper.split('-').next() == Some(needle.as_str())
    })
}

/// Whether `signal` names a specific MCU peripheral alternate function that should be verified
/// against the pin's AF table (as opposed to a generic GPIO/LED/button alias).
fn is_typed_peripheral_signal(signal: &str) -> bool {
    let upper = signal.trim().to_ascii_uppercase();
    const PREFIXES: &[&str] = &[
        "USART", "UART", "LPUART", "SPI", "I2C", "I2S", "CAN", "FDCAN", "TIM", "USB", "SWDIO",
        "SWCLK", "JTAG", "JTMS", "JTCK", "ADC", "DAC", "PWM", "ETH", "SDIO", "QSPI",
    ];
    PREFIXES.iter().any(|p| upper.starts_with(p))
}

/// Whether `signal` is an expected system/clock/reset signal allowed on fixed System/Reset pins.
fn is_system_signal(signal: &str) -> bool {
    let upper = signal.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "HSE_IN"
            | "HSE_OUT"
            | "OSC_IN"
            | "OSC_OUT"
            | "OSC32_IN"
            | "OSC32_OUT"
            | "XTAL1"
            | "XTAL2"
            | "NRST"
            | "RESET"
            | "BOOT0"
            | "BOOT1"
            | "EN"
            | "CHIP_PU"
    )
}

/// Infer the expected peripheral class from a peer component label (e.g. `"U2:CH340C"` -> `"UART"`).
pub fn infer_peripheral_from_peer(peer: &str) -> Option<&'static str> {
    let upper = peer.to_ascii_uppercase();
    if upper.contains("CH340") || upper.contains("CP210") || upper.contains("FT232") {
        Some("UART")
    } else if upper.contains("TJA1050")
        || upper.contains("SN65HVD")
        || upper.contains("SIT1050")
        || upper.contains("MCP2551")
    {
        Some("CAN")
    } else if upper.contains("MHZ") || upper.contains("XTAL") || upper.contains("OSC") {
        Some("OSC")
    } else if upper.contains("SWD") || upper.contains("STLINK") || upper.contains("JTAG") {
        Some("DEBUG")
    } else {
        None
    }
}

fn signal_matches_inferred_class(signal: &str, expected: &str) -> bool {
    let upper = signal.to_ascii_uppercase();
    match expected {
        "UART" => {
            upper.contains("UART")
                || upper.contains("USART")
                || upper.contains("TX")
                || upper.contains("RX")
        }
        "CAN" => upper.contains("CAN"),
        "OSC" => {
            upper.contains("HSE")
                || upper.contains("LSE")
                || upper.contains("OSC")
                || upper.contains("XTAL")
        }
        "DEBUG" => {
            upper.contains("SWD")
                || upper.contains("SWCLK")
                || upper.contains("SWO")
                || upper.contains("JTAG")
                || upper.contains("JTMS")
                || upper.contains("JTCK")
                || upper.contains("NRST")
        }
        _ => true,
    }
}

fn is_esp32s3_strapping_pin(pin: &str) -> bool {
    matches!(
        pin.trim().to_ascii_uppercase().as_str(),
        "GPIO0" | "GPIO3" | "GPIO45" | "GPIO46"
    )
}

/// Run static MCU pinout, alternate-function, debug-interface, and clock-tree checks on a snapshot.
pub fn check_snapshot(snapshot: &SchematicSnapshot) -> CheckReport {
    let mut findings = Vec::new();
    let spec = resolve_chip_spec(&snapshot.mcu.part, Some(&snapshot.mcu.family));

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
                provenance: RuleProvenance::SchematicNetlist,
                pin: Some(pin.clone()),
                message: format!(
                    "Pin {pin} is claimed by multiple signals: {}",
                    signals.join(", ")
                ),
            });
        }
    }

    // 2. Check target SYSCLK against chip clock tree spec and solve PLL/bus dividers.
    let clock_plan = if let Some(target_mhz) = snapshot.mcu.target_sysclk_mhz {
        let limit_mhz = spec.clock.max_sysclk_mhz;
        if target_mhz > limit_mhz {
            findings.push(CheckFinding {
                severity: Severity::Error,
                code: "E002_SYSCLK_OVERCLOCK".to_string(),
                provenance: RuleProvenance::FamilyDatasheetLimit,
                pin: None,
                message: format!(
                    "Target SYSCLK {} MHz exceeds {} ({}) limit ({} MHz)",
                    target_mhz,
                    spec.mcu,
                    spec.provenance.label(),
                    limit_mhz
                ),
            });
            None
        } else {
            let solved_cfg =
                solve_clock_for_target(&spec.clock, spec.clock.default_hse_mhz, target_mhz);
            let rep = evaluate_clock(&spec.clock, &solved_cfg);
            if !rep.is_valid() {
                findings.push(CheckFinding {
                    severity: Severity::Warning,
                    code: "W002_CLOCK_SPEC_WARNING".to_string(),
                    provenance: RuleProvenance::FamilyDatasheetLimit,
                    pin: None,
                    message: format!(
                        "Clock tree warning for {} at {} MHz: {}",
                        spec.mcu,
                        target_mhz,
                        rep.warnings.join("; ")
                    ),
                });
            }
            Some(ClockPlanSummary {
                solved_sysclk_mhz: rep.sysclk_mhz,
                hclk_mhz: rep.hclk_mhz,
                apb1_mhz: rep.apb1_mhz,
                apb2_mhz: rep.apb2_mhz,
                max_sysclk_mhz: limit_mhz,
                valid: rep.is_valid(),
                domains: rep
                    .domains
                    .into_iter()
                    .map(|d| ClockDomainSummary {
                        name: d.name,
                        freq_label: d.freq_label,
                        detail: d.detail,
                        within_spec: d.within_spec,
                    })
                    .collect(),
            })
        }
    } else {
        None
    };

    // 3. When an exact chip spec (ExactPack or BuiltinExact) is available, verify pin existence,
    //    fixed-pin misuse, and peripheral alternate-function compatibility.
    if spec.provenance != PinoutProvenance::FamilyProfile {
        for conn in &snapshot.connections {
            let Some(pin_def) = find_pin(&spec, &conn.pin) else {
                findings.push(CheckFinding {
                    severity: Severity::Error,
                    code: "E003_UNKNOWN_PIN".to_string(),
                    provenance: RuleProvenance::ExactPinMatrix,
                    pin: Some(conn.pin.clone()),
                    message: format!(
                        "Pin {} does not exist on {} ({}, {})",
                        conn.pin,
                        spec.mcu,
                        spec.package,
                        spec.provenance.label()
                    ),
                });
                continue;
            };

            if let Some(fixed_role) = pin_def.fixed_role {
                let allowed_fixed = matches!(fixed_role, PinRole::System | PinRole::Reset)
                    && is_system_signal(&conn.signal);
                if !allowed_fixed {
                    findings.push(CheckFinding {
                        severity: Severity::Error,
                        code: "E004_FIXED_PIN_MISUSE".to_string(),
                        provenance: RuleProvenance::ExactPinMatrix,
                        pin: Some(conn.pin.clone()),
                        message: format!(
                            "Pin {} on {} is a fixed {:?} pin and cannot carry signal `{}`",
                            pin_def.name, spec.mcu, fixed_role, conn.signal
                        ),
                    });
                }
                continue;
            }

            if is_typed_peripheral_signal(&conn.signal) {
                let sig_upper = conn.signal.trim().to_ascii_uppercase();
                let supported = pin_def
                    .functions
                    .iter()
                    .any(|f| f.to_ascii_uppercase() == sig_upper);
                if !supported {
                    let candidates = find_pins_for_signal(&spec, &conn.signal);
                    let hint = if candidates.is_empty() {
                        "no alternate pin found in current chip spec".to_string()
                    } else {
                        format!("candidate pins: {}", candidates.join(", "))
                    };
                    findings.push(CheckFinding {
                        severity: Severity::Error,
                        code: "E005_UNSUPPORTED_AF".to_string(),
                        provenance: RuleProvenance::ExactPinMatrix,
                        pin: Some(conn.pin.clone()),
                        message: format!(
                            "Pin {} on {} ({}) does not support signal `{}`; {}",
                            pin_def.name,
                            spec.mcu,
                            spec.provenance.label(),
                            conn.signal,
                            hint
                        ),
                    });
                }
            }
        }
    }

    // 4. Warn if STM32/GD32 design omits SWDIO or SWCLK debug pins.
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
                provenance: RuleProvenance::FamilyDatasheetLimit,
                pin: None,
                message: "SWD debug pins (SWDIO/SWCLK) are incomplete; flashing/debugging may require BOOT0 UART recovery.".to_string(),
            });
        }
    }

    // 5. Cross-check peer component topology and ESP32-S3 strapping pins.
    for conn in &snapshot.connections {
        if let Some(peer) = conn.peer.as_deref() {
            if let Some(expected_class) = infer_peripheral_from_peer(peer) {
                if !signal_matches_inferred_class(&conn.signal, expected_class) {
                    findings.push(CheckFinding {
                        severity: Severity::Warning,
                        code: "W003_TOPOLOGY_MISMATCH".to_string(),
                        provenance: RuleProvenance::PeerTopologyInferred,
                        pin: Some(conn.pin.clone()),
                        message: format!(
                            "Pin {} connects to peer `{peer}` (inferred {expected_class}), but declared signal is `{}`",
                            conn.pin, conn.signal
                        ),
                    });
                }
            }
        }
        if fam == "esp32s3" && is_esp32s3_strapping_pin(&conn.pin) {
            findings.push(CheckFinding {
                severity: Severity::Warning,
                code: "W004_STRAPPING_PIN".to_string(),
                provenance: RuleProvenance::ExactPinMatrix,
                pin: Some(conn.pin.clone()),
                message: format!(
                    "ESP32-S3 strapping pin {} is assigned to `{}`; verify external pull-up/down does not disrupt boot mode",
                    conn.pin, conn.signal
                ),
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
        chip_provenance: spec.provenance.label().to_string(),
        passed: errors == 0,
        errors,
        warnings,
        clock_plan,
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
        assert_eq!(report.chip_provenance, "Builtin Exact");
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
    fn detects_unsupported_af_unknown_pin_and_suggests_candidate() {
        let snap = SchematicSnapshot {
            project: "af-mismatch".to_string(),
            revision: "rev-a".to_string(),
            mcu: sample_mcu(),
            connections: vec![
                PinConnection {
                    pin: "PA7".to_string(),
                    net: "TX_WRONG".to_string(),
                    signal: "USART1_TX".to_string(),
                    peer: None,
                },
                PinConnection {
                    pin: "PZ99".to_string(),
                    net: "BAD_PIN".to_string(),
                    signal: "LED".to_string(),
                    peer: None,
                },
                PinConnection {
                    pin: "PA13".to_string(),
                    net: "SWDIO".to_string(),
                    signal: "SWDIO".to_string(),
                    peer: None,
                },
                PinConnection {
                    pin: "PA14".to_string(),
                    net: "SWCLK".to_string(),
                    signal: "SWCLK".to_string(),
                    peer: None,
                },
            ],
        };

        let report = check_snapshot(&snap);
        assert!(!report.passed);
        assert!(report
            .clock_plan
            .as_ref()
            .is_some_and(|c| c.valid && c.solved_sysclk_mhz == 72));
        let af_err = report
            .findings
            .iter()
            .find(|f| f.code == "E005_UNSUPPORTED_AF")
            .expect("expected E005_UNSUPPORTED_AF");
        assert!(af_err.message.contains("PA9"));
        assert!(report.findings.iter().any(|f| f.code == "E003_UNKNOWN_PIN"));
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

    #[test]
    fn detects_peer_topology_mismatch_and_esp32s3_strapping_pin() {
        let snap = SchematicSnapshot {
            project: "esp-demo".to_string(),
            revision: "rev-a".to_string(),
            mcu: McuInfo {
                designator: "U1".to_string(),
                part: "ESP32-S3-WROOM-1".to_string(),
                package: "QFN-56".to_string(),
                family: "esp32s3".to_string(),
                target_sysclk_mhz: Some(240),
            },
            connections: vec![
                PinConnection {
                    pin: "GPIO10".to_string(),
                    net: "SENSOR_BUS".to_string(),
                    signal: "SENSOR_DATA".to_string(),
                    peer: Some("U2:CH340C".to_string()),
                },
                PinConnection {
                    pin: "GPIO45".to_string(),
                    net: "LED_CTRL".to_string(),
                    signal: "LED_OUT".to_string(),
                    peer: None,
                },
            ],
        };

        let report = check_snapshot(&snap);
        assert!(report.passed);
        assert!(report.findings.iter().any(|f| {
            f.code == "W003_TOPOLOGY_MISMATCH"
                && f.provenance == RuleProvenance::PeerTopologyInferred
        }));
        assert!(report.findings.iter().any(|f| {
            f.code == "W004_STRAPPING_PIN" && f.provenance == RuleProvenance::ExactPinMatrix
        }));
    }
}
