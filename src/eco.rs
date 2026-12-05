//! Evidence-driven Hardware ECO (Engineering Change Order) planner.
//!
//! Combines a schematic snapshot, static MCU checks, optional real-board debug evidence
//! (`evidence.json`), and optional ELF memory usage to produce an auditable Rev A -> Rev B
//! revision plan for EasyEDA Pro / `easyeda-agent` (always requiring human approval).

use crate::checker::check_snapshot;
use crate::chip_cfg::{find_pins_for_signal, resolve_chip_spec};
use crate::model::{SchematicSnapshot, Severity};
use crate::monitor::BenchEvidence;
use crate::size::ElfMemoryReport;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Priority level for an ECO action item.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EcoPriority {
    Critical,
    High,
    Medium,
}

/// Target domain of a proposed hardware/firmware revision action.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EcoDomain {
    Schematic,
    Layout,
    Firmware,
    Architecture,
}

/// One auditable, provenance-backed hardware or firmware change proposal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EcoAction {
    pub id: String,
    pub priority: EcoPriority,
    pub domain: EcoDomain,
    pub target: String,
    pub reason: String,
    pub recommendation: String,
    pub evidence_source: String,
}

/// Complete Rev A -> Rev B Engineering Change Order plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EcoReport {
    pub project: String,
    pub revision: String,
    pub mcu: String,
    pub chip_provenance: String,
    pub requires_human_approval: bool,
    pub actions: Vec<EcoAction>,
}

/// Generate a deterministic, evidence-backed ECO plan from schematic, bench, and ELF inputs.
pub fn plan_eco(
    snapshot: &SchematicSnapshot,
    evidence: Option<&BenchEvidence>,
    elf_report: Option<&ElfMemoryReport>,
    flash_capacity_bytes: Option<u64>,
) -> EcoReport {
    let check = check_snapshot(snapshot);
    let spec = resolve_chip_spec(&snapshot.mcu.part, Some(&snapshot.mcu.family));
    let used_pins: BTreeSet<String> = snapshot
        .connections
        .iter()
        .map(|c| c.pin.trim().to_ascii_uppercase())
        .collect();

    let mut actions = Vec::new();
    let mut seq = 1usize;
    let mut push_action = |priority: EcoPriority,
                           domain: EcoDomain,
                           target: String,
                           reason: String,
                           recommendation: String,
                           evidence_source: String| {
        actions.push(EcoAction {
            id: format!("ECO-{seq:03}"),
            priority,
            domain,
            target,
            reason,
            recommendation,
            evidence_source,
        });
        seq += 1;
    };

    // 1. Convert static schematic check errors/warnings into concrete schematic ECOs.
    for finding in &check.findings {
        match finding.code.as_str() {
            "E001_PIN_CONFLICT" | "E005_UNSUPPORTED_AF" | "E004_FIXED_PIN_MISUSE" => {
                let pin_label = finding.pin.clone().unwrap_or_else(|| "MCU".to_string());
                let free_hint = snapshot
                    .connections
                    .iter()
                    .find(|c| {
                        finding
                            .pin
                            .as_deref()
                            .is_some_and(|p| p.eq_ignore_ascii_case(&c.pin))
                    })
                    .map(|conn| {
                        let candidates: Vec<String> = find_pins_for_signal(&spec, &conn.signal)
                            .into_iter()
                            .filter(|p| !used_pins.contains(&p.to_ascii_uppercase()))
                            .collect();
                        if candidates.is_empty() {
                            "Reassign one conflicting peripheral to an unused AF-compatible pin."
                                .to_string()
                        } else {
                            format!(
                                "Move `{}` to an unused AF-compatible pin: {}",
                                conn.signal,
                                candidates.join(", ")
                            )
                        }
                    })
                    .unwrap_or_else(|| {
                        "Reassign conflicting signal to an unused AF-compatible pin.".to_string()
                    });

                push_action(
                    EcoPriority::Critical,
                    EcoDomain::Schematic,
                    pin_label,
                    finding.message.clone(),
                    free_hint,
                    format!("static_check:{}:{:?}", finding.code, finding.provenance),
                );
            }
            "E002_SYSCLK_OVERCLOCK" => {
                push_action(
                    EcoPriority::Critical,
                    EcoDomain::Firmware,
                    snapshot.mcu.part.clone(),
                    finding.message.clone(),
                    format!(
                        "Lower target_sysclk_mhz to <= {} MHz or upgrade MCU family.",
                        spec.clock.max_sysclk_mhz
                    ),
                    format!("static_check:{}:{:?}", finding.code, finding.provenance),
                );
            }
            "W004_STRAPPING_PIN" => {
                let pin_label = finding
                    .pin
                    .clone()
                    .unwrap_or_else(|| "STRAPPING".to_string());
                push_action(
                    EcoPriority::Medium,
                    EcoDomain::Schematic,
                    pin_label,
                    finding.message.clone(),
                    "Relocate non-boot peripheral off strapping pin or add weak pull-up/down resistors to guarantee normal boot state.".to_string(),
                    format!("static_check:{}:{:?}", finding.code, finding.provenance),
                );
            }
            _ if finding.severity == Severity::Error => {
                push_action(
                    EcoPriority::Critical,
                    EcoDomain::Schematic,
                    finding
                        .pin
                        .clone()
                        .unwrap_or_else(|| snapshot.mcu.part.clone()),
                    finding.message.clone(),
                    "Resolve schematic pin assignment error before PCB fabrication.".to_string(),
                    format!("static_check:{}:{:?}", finding.code, finding.provenance),
                );
            }
            _ => {}
        }
    }

    // 2. Translate real-board bench evidence into schematic/layout/firmware ECO actions.
    if let Some(ev) = evidence {
        for sym in &ev.symptoms {
            match sym.code.as_str() {
                "SYM_BOOT_DOWNLOAD_MODE" => {
                    let strapping_pins: Vec<String> = snapshot
                        .connections
                        .iter()
                        .filter(|c| {
                            matches!(
                                c.pin.trim().to_ascii_uppercase().as_str(),
                                "GPIO0" | "GPIO3" | "GPIO45" | "GPIO46" | "BOOT0"
                            )
                        })
                        .map(|c| format!("{} ({})", c.pin, c.signal))
                        .collect();
                    let target = if strapping_pins.is_empty() {
                        "BOOT / Strapping Pins".to_string()
                    } else {
                        strapping_pins.join(", ")
                    };
                    push_action(
                        EcoPriority::Critical,
                        EcoDomain::Schematic,
                        target,
                        format!("Bench capture showed unintended ROM download mode: `{}`", sym.evidence_line),
                        "Move external load off boot strapping pin or add 10k pull-up/pull-down and verify USB-JTAG DTR/RTS reset strapping.".to_string(),
                        format!("bench_evidence:{}", sym.code),
                    );
                }
                "SYM_I2C_BUS_ERROR" => {
                    let i2c_nets: Vec<String> = snapshot
                        .connections
                        .iter()
                        .filter(|c| c.signal.to_ascii_uppercase().contains("I2C"))
                        .map(|c| format!("{} ({})", c.pin, c.net))
                        .collect();
                    let target = if i2c_nets.is_empty() {
                        "I2C Bus".to_string()
                    } else {
                        i2c_nets.join(", ")
                    };
                    push_action(
                        EcoPriority::High,
                        EcoDomain::Schematic,
                        target,
                        format!("Bench capture reported I2C failure: `{}`", sym.evidence_line),
                        "Verify 2.2k-4.7k pull-up resistors on SDA/SCL to VDD and confirm SDA/SCL are not swapped at the peer device.".to_string(),
                        format!("bench_evidence:{}", sym.code),
                    );
                }
                "SYM_POWER_OR_WDT_RESET" => {
                    push_action(
                        EcoPriority::High,
                        EcoDomain::Layout,
                        "Power Rail / Decoupling".to_string(),
                        format!("Bench capture detected brownout/WDT reset: `{}`", sym.evidence_line),
                        "Place 100nF + 10uF decoupling capacitors adjacent to MCU VDD/VSS pins, widen power traces, and check LDO/DC-DC peak current margin.".to_string(),
                        format!("bench_evidence:{}", sym.code),
                    );
                }
                "SYM_FIRMWARE_CRASH" => {
                    let bt = if ev.decoded_backtraces.is_empty() {
                        "Inspect crash log with firmware ELF via `ravomio monitor --elf`."
                            .to_string()
                    } else {
                        format!(
                            "Inspect decoded fault frames: {}",
                            ev.decoded_backtraces.join(" | ")
                        )
                    };
                    push_action(
                        EcoPriority::High,
                        EcoDomain::Firmware,
                        snapshot.mcu.part.clone(),
                        format!(
                            "Bench capture recorded runtime fault: `{}`",
                            sym.evidence_line
                        ),
                        bt,
                        format!("bench_evidence:{}", sym.code),
                    );
                }
                _ => {}
            }
        }

        if let Some(noise_mv) = ev.adc_noise_mv {
            if noise_mv > 15.0 {
                let adc_pins: Vec<String> = snapshot
                    .connections
                    .iter()
                    .filter(|c| c.signal.to_ascii_uppercase().contains("ADC"))
                    .map(|c| format!("{} ({})", c.pin, c.net))
                    .collect();
                let target = if adc_pins.is_empty() {
                    "Analog / ADC Routing".to_string()
                } else {
                    adc_pins.join(", ")
                };
                push_action(
                    EcoPriority::High,
                    EcoDomain::Layout,
                    target,
                    format!("Measured ADC noise std-dev is {noise_mv:.1} mV (> 15.0 mV threshold)."),
                    "Route ADC traces away from DC-DC switching inductors, add ground guard vias/plane isolation, and place RC filter + VDDA ferrite/decoupling near the MCU.".to_string(),
                    "bench_evidence:adc_noise_mv".to_string(),
                );
            }
        }
    }

    // 3. Check ELF Flash headroom pressure for potential MCU upgrade ECO.
    if let (Some(elf), Some(cap)) = (elf_report, flash_capacity_bytes) {
        if cap > 0 && elf.flash_bytes.saturating_mul(100) >= cap.saturating_mul(85) {
            let pct = (elf.flash_bytes as f64 / cap as f64) * 100.0;
            push_action(
                EcoPriority::Medium,
                EcoDomain::Architecture,
                snapshot.mcu.part.clone(),
                format!(
                    "Firmware Flash usage is {} B / {} B ({pct:.1}%, >= 85% headroom threshold).",
                    elf.flash_bytes, cap
                ),
                "Evaluate upgrading to a pin-compatible larger-Flash MCU variant and verify migration with `ravomio diff`.".to_string(),
                "elf_size:flash_headroom".to_string(),
            );
        }
    }

    EcoReport {
        project: snapshot.project.clone(),
        revision: snapshot.revision.clone(),
        mcu: snapshot.mcu.part.clone(),
        chip_provenance: check.chip_provenance,
        requires_human_approval: true,
        actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{McuInfo, PinConnection};
    use crate::monitor::{BenchSymptom, ResetStrategy};

    #[test]
    fn generates_schematic_and_layout_ecos_from_bench_evidence() {
        let snap = SchematicSnapshot {
            project: "esp32s3-ctrl".to_string(),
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
                    pin: "GPIO0".to_string(),
                    net: "EXT_BTN".to_string(),
                    signal: "BTN_IN".to_string(),
                    peer: None,
                },
                PinConnection {
                    pin: "GPIO4".to_string(),
                    net: "CURR_SENSE".to_string(),
                    signal: "ADC1_CH3".to_string(),
                    peer: None,
                },
            ],
        };
        let ev = BenchEvidence {
            port: "/dev/ttyACM0".to_string(),
            baud: 115_200,
            mcu: Some("ESP32-S3".to_string()),
            reset: Some(ResetStrategy::EspUsbJtag),
            matched_pattern: false,
            captured_lines: vec!["waiting for download".to_string()],
            decoded_backtraces: Vec::new(),
            symptoms: vec![BenchSymptom {
                code: "SYM_BOOT_DOWNLOAD_MODE".to_string(),
                summary: "download mode".to_string(),
                evidence_line: "waiting for download".to_string(),
            }],
            adc_noise_mv: Some(28.5),
        };

        let eco = plan_eco(&snap, Some(&ev), None, None);
        assert!(eco.requires_human_approval);
        assert!(eco
            .actions
            .iter()
            .any(|a| a.domain == EcoDomain::Schematic && a.target.contains("GPIO0")));
        assert!(eco
            .actions
            .iter()
            .any(|a| a.domain == EcoDomain::Layout && a.target.contains("GPIO4")));
    }
}
