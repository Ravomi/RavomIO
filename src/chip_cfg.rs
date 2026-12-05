//! Data-driven MCU pinout, Chip Pack loader, clock tree solver, and `board_init.rs` generator.
//!
//! Migrated from RavomIO core and decoupled from the full board registry so Ravomio can run
//! standalone static pin-AF checks, clock-tree solving, and firmware code generation. Supports:
//! - User-installed JSON Chip Packs (`~/.ravom/packs/<mcu_lower>.json` or `$RAVOM_PACKS_DIR`)
//! - Zero-dependency import of Embassy `stm32-data-generated` chip JSON files
//! - Curated multi-vendor built-in package specs (STM32, ESP32/ESP8266, RP2040/RP2350, AVR, CH32V,
//!   nRF52, 8051/STC)
//! - Deterministic family-profile synthesis with explicit [`PinoutProvenance`]

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// Lightweight MCU/board descriptor used when synthesizing a family profile without a full board registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipDescriptor {
    pub id: String,
    pub platform: String,
    pub mcu: String,
    pub cpu: Option<String>,
    pub rust_target: Option<String>,
}

impl ChipDescriptor {
    /// Construct a descriptor from an MCU part number and optional family/platform hint.
    pub fn from_mcu(part: &str, family: Option<&str>) -> Self {
        let fam = family.unwrap_or("").trim().to_ascii_lowercase();
        let part_lower = part.trim().to_ascii_lowercase();
        let platform = if fam.starts_with("stm32") || part_lower.starts_with("stm32") {
            "ststm32"
        } else if fam.starts_with("gd32") || part_lower.starts_with("gd32") {
            "gd32"
        } else if fam.starts_with("esp32") || part_lower.starts_with("esp32") {
            "espressif32"
        } else if fam.starts_with("esp8266") || part_lower.starts_with("esp8266") {
            "espressif8266"
        } else if fam.starts_with("rp2") || part_lower.starts_with("rp2") {
            "raspberrypi"
        } else if fam.starts_with("ch32") || part_lower.starts_with("ch32") {
            "ch32v"
        } else if fam.starts_with("nrf") || part_lower.starts_with("nrf") {
            "nordicnrf52"
        } else if !fam.is_empty() {
            family.unwrap_or("generic")
        } else {
            "generic"
        };
        Self {
            id: part.trim().to_ascii_lowercase(),
            platform: platform.to_string(),
            mcu: part.trim().to_string(),
            cpu: None,
            rust_target: None,
        }
    }

    /// Qualified `<platform>/<id>` identifier matching Chip Pack lookup conventions.
    pub fn qualified_id(&self) -> String {
        format!("{}/{}", self.platform, self.id)
    }
}

/// Environment variable overriding the default Chip Packs directory (`~/.ravom/packs`).
pub const PACKS_DIR_ENV: &str = "RAVOM_PACKS_DIR";

/// Provenance of a resolved [`ChipPinoutSpec`] so users always know exactness at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PinoutProvenance {
    /// Loaded from an installed or imported JSON Chip Pack (`~/.ravom/packs/`).
    ExactPack,
    /// Curated exact physical package specification compiled into `ravom-core`.
    #[default]
    BuiltinExact,
    /// Deterministically synthesized from MCU family conventions and board metadata.
    FamilyProfile,
}

impl PinoutProvenance {
    /// Compact human-readable badge label for UI headers.
    pub fn label(self) -> &'static str {
        match self {
            Self::ExactPack => "Exact Pack",
            Self::BuiltinExact => "Builtin Exact",
            Self::FamilyProfile => "Family Profile",
        }
    }
}

/// Physical edge of a quad flat package (`LQFP` / `QFN` / `TQFP`) where a pin sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinSide {
    Left,
    Bottom,
    Right,
    Top,
}

/// Classification of a pin function for monochrome luminance hierarchy and conflict checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinRole {
    Power,
    System,
    Gpio,
    Peripheral,
    Reset,
}

/// Definition of a single physical package pin and its alternate functions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinDef {
    /// 1-based physical pin number on the package.
    pub number: u16,
    /// Canonical pin name (e.g. `"PE2"`, `"PA13"`, `"GPIO0"`, `"VDD_1"`).
    pub name: String,
    /// Package edge where this pin is rendered.
    pub side: PinSide,
    /// Whether this pin is fixed power/ground/reset (not user-assignable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_role: Option<PinRole>,
    /// Selectable alternate functions for configurable pins.
    #[serde(default)]
    pub functions: Vec<String>,
}

/// Authentic hardware clock tree architecture for an MCU family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ClockTopology {
    /// STM32 / ARM Cortex-M HSE/HSI -> PLL -> SYSCLK -> AHB/APB1/APB2.
    #[default]
    Stm32Arm,
    /// Espressif XTAL -> BBPLL (480 MHz) -> CPU_CLK / APB_CLK / USB_JTAG / RTC_SLOW.
    Esp32,
    /// Raspberry Pi XOSC -> PLL_SYS + PLL_USB (48 MHz) -> CLK_SYS / CLK_PERI / CLK_ADC / CLK_RTC.
    Rp2xxx,
    /// AVR / 8051 / STM8 / MSP430 direct oscillator -> CLKPR prescaler (no PLL).
    AvrMcs51,
    /// Nordic nRF5x dual HFCLK (64 MHz) + LFCLK (32.768 kHz) architecture.
    NordicHfLf,
}

impl ClockTopology {
    /// Compact architecture badge label for the Clock Tree header.
    pub fn label(self) -> &'static str {
        match self {
            Self::Stm32Arm => "STM32 / ARM Bus",
            Self::Esp32 => "ESP32 BBPLL",
            Self::Rp2xxx => "RP2xxx Dual-PLL",
            Self::AvrMcs51 => "AVR / 8051 Prescaler",
            Self::NordicHfLf => "Nordic HF/LF",
        }
    }

    /// Returns `true` when this clock architecture includes a configurable main PLL.
    pub fn has_pll(self) -> bool {
        matches!(self, Self::Stm32Arm | Self::Esp32 | Self::Rp2xxx)
    }
}

/// Hardware clock tree limits for an MCU family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockTreeSpec {
    /// Hardware clock tree topology for authentic schematic and codegen output.
    #[serde(default)]
    pub topology: ClockTopology,
    /// Internal RC oscillator frequency in MHz.
    pub hsi_mhz: u32,
    /// Default external crystal oscillator frequency in MHz.
    pub default_hse_mhz: u32,
    /// Maximum rated SYSCLK / HCLK frequency in MHz.
    pub max_sysclk_mhz: u32,
    /// Maximum rated APB1 bus frequency in MHz.
    pub max_apb1_mhz: u32,
    /// Maximum rated APB2 bus frequency in MHz.
    pub max_apb2_mhz: u32,
    /// Minimum / maximum PLL input divider M.
    pub pll_m_range: (u32, u32),
    /// Minimum / maximum PLL multiplier N.
    pub pll_n_range: (u32, u32),
    /// Supported PLL output dividers P.
    pub pll_p_options: Vec<u32>,
}

/// Complete data-driven hardware specification for a chip's Pinout & Clock Tree view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChipPinoutSpec {
    pub board_id: String,
    pub mcu: String,
    pub core: String,
    pub package: String,
    pub pins: Vec<PinDef>,
    pub clock: ClockTreeSpec,
    #[serde(default)]
    pub rcc_gpio_base_comment: String,
    #[serde(default)]
    pub provenance: PinoutProvenance,
}

/// Selected system clock source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ClockSource {
    #[default]
    Hsi,
    Hse,
    PllHsi,
    PllHse,
}

impl ClockSource {
    /// All selectable clock sources in UI order.
    pub const ALL: &'static [Self] = &[Self::Hsi, Self::Hse, Self::PllHsi, Self::PllHse];

    /// Compact label for the Clock Tree UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Hsi => "HSI",
            Self::Hse => "HSE",
            Self::PllHsi => "PLL (HSI)",
            Self::PllHse => "PLL (HSE)",
        }
    }
}

/// User-configured clock tree parameters persisted in `ravom-pins.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockConfig {
    pub source: ClockSource,
    pub hse_mhz: u32,
    pub pll_m: u32,
    pub pll_n: u32,
    pub pll_p: u32,
    pub ahb_div: u32,
    pub apb1_div: u32,
    pub apb2_div: u32,
}

/// User assignment for a single configurable MCU pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinAssignment {
    /// Selected function name (e.g. `"GPIO_Output"`, `"USART2_TX"`).
    pub function: String,
    /// Optional user signal label (e.g. `"LED_BLUE"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// Persistent pinout and clock configuration stored in `<project>/ravom-pins.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChipConfig {
    pub board_id: String,
    pub mcu: String,
    pub clock: ClockConfig,
    #[serde(default)]
    pub pins: BTreeMap<String, PinAssignment>,
}

/// Authentic peripheral or bus clock branch reading computed by [`evaluate_clock`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockDomainReading {
    /// Hardware clock domain name (e.g. `"HCLK"`, `"APB_CLK"`, `"CLK_USB"`, `"HFCLK / CPU"`).
    pub name: String,
    /// Formatted frequency reading (e.g. `"160 MHz"`, `"48 MHz"`, `"32.768 kHz"`).
    pub freq_label: String,
    /// Source, divider, or hardware limit annotation.
    pub detail: String,
    /// `true` when this domain is within rated hardware limits.
    pub within_spec: bool,
}

/// Computed bus frequencies and constraint checks for a [`ClockConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockReport {
    pub input_mhz: u32,
    pub vco_mhz: u32,
    pub sysclk_mhz: u32,
    pub hclk_mhz: u32,
    pub apb1_mhz: u32,
    pub apb2_mhz: u32,
    pub warnings: Vec<String>,
    pub domains: Vec<ClockDomainReading>,
}

impl ClockReport {
    /// Returns `true` when all bus frequencies are within rated limits.
    pub fn is_valid(&self) -> bool {
        self.warnings.is_empty()
    }
}

/// Supported AHB / APB prescaler options.
pub const AHB_DIVS: &[u32] = &[1, 2, 4, 8, 16];
/// Supported APB1 / APB2 prescaler options.
pub const APB_DIVS: &[u32] = &[1, 2, 4, 8, 16];

/// Evaluate a [`ClockConfig`] against [`ClockTreeSpec`] hardware limits.
pub fn evaluate_clock(spec: &ClockTreeSpec, cfg: &ClockConfig) -> ClockReport {
    let input_mhz = match cfg.source {
        ClockSource::Hsi | ClockSource::PllHsi => spec.hsi_mhz,
        ClockSource::Hse | ClockSource::PllHse => cfg.hse_mhz.max(1),
    };
    let pll_m = cfg.pll_m.max(1);
    let pll_p = cfg.pll_p.max(1);
    let vco_mhz = if spec.topology.has_pll() {
        input_mhz.saturating_mul(cfg.pll_n) / pll_m
    } else {
        input_mhz
    };
    let sysclk_mhz = match cfg.source {
        ClockSource::Hsi | ClockSource::Hse => input_mhz,
        ClockSource::PllHsi | ClockSource::PllHse => {
            if spec.topology.has_pll() {
                vco_mhz / pll_p
            } else {
                input_mhz
            }
        }
    };
    let ahb_div = cfg.ahb_div.max(1);
    let apb1_div = cfg.apb1_div.max(1);
    let apb2_div = cfg.apb2_div.max(1);
    let hclk_mhz = sysclk_mhz / ahb_div;
    let apb1_mhz = hclk_mhz / apb1_div;
    let apb2_mhz = hclk_mhz / apb2_div;

    let mut warnings = Vec::new();
    if sysclk_mhz == 0 {
        warnings.push("SYSCLK is 0 MHz; check PLL dividers".to_string());
    }
    if sysclk_mhz > spec.max_sysclk_mhz {
        warnings.push(format!(
            "SYSCLK {} MHz exceeds max {} MHz",
            sysclk_mhz, spec.max_sysclk_mhz
        ));
    }
    if apb1_mhz > spec.max_apb1_mhz {
        warnings.push(format!(
            "APB1 {} MHz exceeds max {} MHz",
            apb1_mhz, spec.max_apb1_mhz
        ));
    }
    if apb2_mhz > spec.max_apb2_mhz {
        warnings.push(format!(
            "APB2 {} MHz exceeds max {} MHz",
            apb2_mhz, spec.max_apb2_mhz
        ));
    }

    let domains = match spec.topology {
        ClockTopology::Stm32Arm => {
            let systick_label = if hclk_mhz.is_multiple_of(8) {
                format!("{} MHz", hclk_mhz / 8)
            } else {
                format!("{:.2} MHz", f64::from(hclk_mhz) / 8.0)
            };
            vec![
                ClockDomainReading {
                    name: "HCLK".to_string(),
                    freq_label: format!("{hclk_mhz} MHz"),
                    detail: format!(
                        "AHB /{ahb_div} · Core & DMA (max {} MHz)",
                        spec.max_sysclk_mhz
                    ),
                    within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
                },
                ClockDomainReading {
                    name: "SysTick".to_string(),
                    freq_label: systick_label,
                    detail: "HCLK /8 · Cortex timer".to_string(),
                    within_spec: hclk_mhz > 0,
                },
                ClockDomainReading {
                    name: "APB1 / PCLK1".to_string(),
                    freq_label: format!("{apb1_mhz} MHz"),
                    detail: format!("APB1 /{apb1_div} · max {} MHz", spec.max_apb1_mhz),
                    within_spec: apb1_mhz <= spec.max_apb1_mhz,
                },
                ClockDomainReading {
                    name: "APB2 / PCLK2".to_string(),
                    freq_label: format!("{apb2_mhz} MHz"),
                    detail: format!("APB2 /{apb2_div} · max {} MHz", spec.max_apb2_mhz),
                    within_spec: apb2_mhz <= spec.max_apb2_mhz,
                },
                ClockDomainReading {
                    name: "USB / RNG".to_string(),
                    freq_label: "48 MHz".to_string(),
                    detail: "PLL48 / OTG FS".to_string(),
                    within_spec: true,
                },
                ClockDomainReading {
                    name: "RTC".to_string(),
                    freq_label: "32.768 kHz".to_string(),
                    detail: "LSI / LSE low-speed".to_string(),
                    within_spec: true,
                },
            ]
        }
        ClockTopology::Esp32 => vec![
            ClockDomainReading {
                name: "CPU_CLK".to_string(),
                freq_label: format!("{sysclk_mhz} MHz"),
                detail: format!("BBPLL / CPU div · max {} MHz", spec.max_sysclk_mhz),
                within_spec: sysclk_mhz > 0 && sysclk_mhz <= spec.max_sysclk_mhz,
            },
            ClockDomainReading {
                name: "APB_CLK".to_string(),
                freq_label: format!("{apb1_mhz} MHz"),
                detail: format!("APB /{apb1_div} · max {} MHz", spec.max_apb1_mhz),
                within_spec: apb1_mhz <= spec.max_apb1_mhz,
            },
            ClockDomainReading {
                name: "USB_JTAG".to_string(),
                freq_label: "48 MHz".to_string(),
                detail: "BBPLL /10 · USB Serial/JTAG".to_string(),
                within_spec: true,
            },
            ClockDomainReading {
                name: "RTC_SLOW".to_string(),
                freq_label: "150 kHz".to_string(),
                detail: "RC_SLOW · Deep-sleep RTC".to_string(),
                within_spec: true,
            },
        ],
        ClockTopology::Rp2xxx => vec![
            ClockDomainReading {
                name: "CLK_SYS".to_string(),
                freq_label: format!("{sysclk_mhz} MHz"),
                detail: format!("PLL_SYS · max {} MHz", spec.max_sysclk_mhz),
                within_spec: sysclk_mhz > 0 && sysclk_mhz <= spec.max_sysclk_mhz,
            },
            ClockDomainReading {
                name: "CLK_PERI".to_string(),
                freq_label: format!("{hclk_mhz} MHz"),
                detail: "UART / SPI / I2C peripherals".to_string(),
                within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
            },
            ClockDomainReading {
                name: "CLK_USB".to_string(),
                freq_label: "48 MHz".to_string(),
                detail: "PLL_USB · Full-Speed USB".to_string(),
                within_spec: true,
            },
            ClockDomainReading {
                name: "CLK_ADC".to_string(),
                freq_label: "48 MHz".to_string(),
                detail: "PLL_USB · 500 kS/s SAR ADC".to_string(),
                within_spec: true,
            },
            ClockDomainReading {
                name: "CLK_RTC".to_string(),
                freq_label: "46.875 kHz".to_string(),
                detail: "PLL_USB /1024 · Real-Time Clock".to_string(),
                within_spec: true,
            },
        ],
        ClockTopology::AvrMcs51 => {
            let adc_khz = (hclk_mhz.saturating_mul(1000)) / 128;
            vec![
                ClockDomainReading {
                    name: "CPU_CLK".to_string(),
                    freq_label: format!("{hclk_mhz} MHz"),
                    detail: format!(
                        "CLKPR /{ahb_div} · max {} MHz (no PLL)",
                        spec.max_sysclk_mhz
                    ),
                    within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
                },
                ClockDomainReading {
                    name: "IO_CLK".to_string(),
                    freq_label: format!("{hclk_mhz} MHz"),
                    detail: "Synchronous GPIO / UART / SPI".to_string(),
                    within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
                },
                ClockDomainReading {
                    name: "ADC_CLK".to_string(),
                    freq_label: format!("{adc_khz} kHz"),
                    detail: "CPU /128 · SAR ADC prescaler".to_string(),
                    within_spec: adc_khz > 0 && adc_khz <= 200,
                },
                ClockDomainReading {
                    name: "TIMER_CLK".to_string(),
                    freq_label: format!("{hclk_mhz} MHz"),
                    detail: "Timer/Counter prescaler input".to_string(),
                    within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
                },
            ]
        }
        ClockTopology::NordicHfLf => vec![
            ClockDomainReading {
                name: "HFCLK / CPU".to_string(),
                freq_label: format!("{hclk_mhz} MHz"),
                detail: format!("HFINT / HFXO · max {} MHz", spec.max_sysclk_mhz),
                within_spec: hclk_mhz > 0 && hclk_mhz <= spec.max_sysclk_mhz,
            },
            ClockDomainReading {
                name: "RADIO_CLK".to_string(),
                freq_label: "64 MHz".to_string(),
                detail: "32 MHz HFXO x2 · BLE / 802.15.4".to_string(),
                within_spec: true,
            },
            ClockDomainReading {
                name: "LFCLK / RTC".to_string(),
                freq_label: "32.768 kHz".to_string(),
                detail: "LFXO / LFRC · Low-power RTC".to_string(),
                within_spec: true,
            },
        ],
    };

    ClockReport {
        input_mhz,
        vco_mhz,
        sysclk_mhz,
        hclk_mhz,
        apb1_mhz,
        apb2_mhz,
        warnings,
        domains,
    }
}

/// Solve a valid PLL + bus prescaler configuration close to `target_sysclk_mhz`.
pub fn solve_clock_for_target(
    spec: &ClockTreeSpec,
    hse_mhz: u32,
    target_sysclk_mhz: u32,
) -> ClockConfig {
    let target = target_sysclk_mhz.clamp(1, spec.max_sysclk_mhz.max(1));
    let hse = hse_mhz.max(1);
    if target == spec.hsi_mhz {
        let apb1_div = *APB_DIVS
            .iter()
            .find(|&&d| target / d <= spec.max_apb1_mhz)
            .unwrap_or(&4);
        let apb2_div = *APB_DIVS
            .iter()
            .find(|&&d| target / d <= spec.max_apb2_mhz)
            .unwrap_or(&2);
        return ClockConfig {
            source: ClockSource::Hsi,
            hse_mhz: hse,
            pll_m: 1,
            pll_n: 8,
            pll_p: 2,
            ahb_div: 1,
            apb1_div,
            apb2_div,
        };
    }
    if target == hse || !spec.topology.has_pll() {
        let use_hsi = !spec.topology.has_pll()
            && spec.hsi_mhz <= spec.max_sysclk_mhz
            && (hse > spec.max_sysclk_mhz || target.abs_diff(spec.hsi_mhz) < target.abs_diff(hse));
        let base_mhz = if use_hsi { spec.hsi_mhz } else { hse };
        let ahb_div = *AHB_DIVS
            .iter()
            .find(|&&d| base_mhz / d <= target && base_mhz / d > 0)
            .unwrap_or(&1);
        let hclk = base_mhz / ahb_div;
        let apb1_div = *APB_DIVS
            .iter()
            .find(|&&d| hclk / d <= spec.max_apb1_mhz)
            .unwrap_or(&4);
        let apb2_div = *APB_DIVS
            .iter()
            .find(|&&d| hclk / d <= spec.max_apb2_mhz)
            .unwrap_or(&2);
        return ClockConfig {
            source: if use_hsi {
                ClockSource::Hsi
            } else {
                ClockSource::Hse
            },
            hse_mhz: hse,
            pll_m: 1,
            pll_n: 1,
            pll_p: 1,
            ahb_div,
            apb1_div,
            apb2_div,
        };
    }

    let mut best = ClockConfig {
        source: ClockSource::PllHse,
        hse_mhz: hse,
        pll_m: spec.pll_m_range.0.max(1),
        pll_n: spec.pll_n_range.0.max(1),
        pll_p: *spec.pll_p_options.first().unwrap_or(&2),
        ahb_div: 1,
        apb1_div: 1,
        apb2_div: 1,
    };
    let mut best_err = u32::MAX;

    let m_lo = spec.pll_m_range.0.max(1);
    let m_hi = spec.pll_m_range.1.max(m_lo);
    let n_lo = spec.pll_n_range.0.max(1);
    let n_hi = spec.pll_n_range.1.max(n_lo);

    for m in m_lo..=m_hi {
        if !hse.is_multiple_of(m) && m > 2 {
            continue;
        }
        for &p in &spec.pll_p_options {
            let p = p.max(1);
            let desired_n = (target.saturating_mul(m).saturating_mul(p)) / hse;
            let n = desired_n.clamp(n_lo, n_hi);
            let sys = (hse.saturating_mul(n) / m) / p;
            if sys == 0 || sys > spec.max_sysclk_mhz {
                continue;
            }
            let err = target.abs_diff(sys);
            if err < best_err {
                best_err = err;
                let apb1_div = *APB_DIVS
                    .iter()
                    .find(|&&d| sys / d <= spec.max_apb1_mhz)
                    .unwrap_or(&4);
                let apb2_div = *APB_DIVS
                    .iter()
                    .find(|&&d| sys / d <= spec.max_apb2_mhz)
                    .unwrap_or(&2);
                best = ClockConfig {
                    source: ClockSource::PllHse,
                    hse_mhz: hse,
                    pll_m: m,
                    pll_n: n,
                    pll_p: p,
                    ahb_div: 1,
                    apb1_div,
                    apb2_div,
                };
                if err == 0 {
                    return best;
                }
            }
        }
    }
    best
}

/// Detect duplicate peripheral assignments or disabled SWD debug pins.
pub fn check_pin_conflicts(cfg: &ChipConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut signal_owners: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (pin, assign) in &cfg.pins {
        let f = assign.function.as_str();
        if f != "GPIO_Output" && f != "GPIO_Input" && f != "Analog" && f != "Reset" {
            signal_owners.entry(f).or_default().push(pin.as_str());
        }
        if (pin == "PA13" && f != "SWDIO") || (pin == "PA14" && f != "SWCLK") {
            warnings.push(format!(
                "{pin} reassigned to `{f}` (may disable SWD debugging)"
            ));
        }
    }
    for (sig, pins) in signal_owners {
        if pins.len() > 1 {
            warnings.push(format!(
                "Signal `{sig}` assigned to multiple pins: {}",
                pins.join(", ")
            ));
        }
    }
    warnings
}

// ---------------------------------------------------------------------------
// Chip Pack Discovery, Loading & Persistence
// ---------------------------------------------------------------------------

/// Return the Chip Packs directory (`$RAVOM_PACKS_DIR`, or `~/.ravom/packs`).
pub fn packs_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os(PACKS_DIR_ENV) {
        if !override_dir.is_empty() {
            return Some(PathBuf::from(override_dir));
        }
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(".ravom").join("packs"))
}

fn sanitize_pack_stem(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name).trim();
    base.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn compact_key(s: &str) -> String {
    s.rsplit('/')
        .next()
        .unwrap_or(s)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn load_chip_pack_in_dir(dir: &Path, mcu_or_board: &str) -> Option<ChipPinoutSpec> {
    let trimmed = mcu_or_board.trim();
    if trimmed.is_empty() || !dir.is_dir() {
        return None;
    }

    let stem = sanitize_pack_stem(trimmed);
    let direct = dir.join(format!("{stem}.json"));
    if direct.is_file() {
        if let Ok(text) = fs::read_to_string(&direct) {
            if let Ok(mut spec) = serde_json::from_str::<ChipPinoutSpec>(&text) {
                spec.provenance = PinoutProvenance::ExactPack;
                return Some(spec);
            }
        }
    }

    let query_compact = compact_key(trimmed);
    if query_compact.is_empty() {
        return None;
    }

    let installed = list_chip_packs_in_dir(dir);
    for spec in &installed {
        if compact_key(&spec.mcu) == query_compact || compact_key(&spec.board_id) == query_compact {
            return Some(spec.clone());
        }
    }
    None
}

fn save_chip_pack_in_dir(dir: &Path, spec: &ChipPinoutSpec) -> Result<PathBuf> {
    let stem = sanitize_pack_stem(if spec.mcu.trim().is_empty() {
        &spec.board_id
    } else {
        &spec.mcu
    });
    if stem.is_empty() {
        return Err(AppError::ChipPack(
            "chip pack requires a non-empty `mcu` or `board_id`".to_string(),
        ));
    }
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{stem}.json"));
    let json = serde_json::to_string_pretty(spec)?;
    fs::write(&path, json)?;
    Ok(path)
}

fn list_chip_packs_in_dir(dir: &Path) -> Vec<ChipPinoutSpec> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(mut spec) = serde_json::from_str::<ChipPinoutSpec>(&text) {
            spec.provenance = PinoutProvenance::ExactPack;
            packs.push(spec);
        }
    }
    packs.sort_by(|a, b| a.mcu.cmp(&b.mcu).then_with(|| a.board_id.cmp(&b.board_id)));
    packs
}

/// Load a Chip Pack from [`packs_dir`] matching `mcu_or_board` (by filename, `mcu`, or `board_id`).
pub fn load_chip_pack(mcu_or_board: &str) -> Option<ChipPinoutSpec> {
    let dir = packs_dir()?;
    load_chip_pack_in_dir(&dir, mcu_or_board)
}

/// Persist a [`ChipPinoutSpec`] as `<packs_dir>/<mcu_lower>.json`.
pub fn save_chip_pack(spec: &ChipPinoutSpec) -> Result<PathBuf> {
    let dir = packs_dir().ok_or_else(|| {
        AppError::ChipPack(
            "unable to determine chip packs directory (HOME / RAVOM_PACKS_DIR unset)".to_string(),
        )
    })?;
    save_chip_pack_in_dir(&dir, spec)
}

/// List all valid JSON Chip Packs installed in [`packs_dir`], sorted by MCU name.
pub fn list_installed_chip_packs() -> Vec<ChipPinoutSpec> {
    let Some(dir) = packs_dir() else {
        return Vec::new();
    };
    list_chip_packs_in_dir(&dir)
}

// ---------------------------------------------------------------------------
// Embassy `stm32-data-generated` JSON Importer
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Stm32DataChip {
    name: String,
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    packages: Vec<Stm32DataPackage>,
    #[serde(default)]
    cores: Vec<Stm32DataCore>,
}

#[derive(Debug, Deserialize)]
struct Stm32DataPackage {
    #[serde(default)]
    name: String,
    package: String,
    #[serde(default)]
    pins: Vec<Stm32DataPin>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Stm32PinPosition {
    Num(u16),
    Str(String),
}

impl Stm32PinPosition {
    fn as_pin_number(&self) -> Option<u16> {
        match self {
            Self::Num(n) if *n > 0 => Some(*n),
            Self::Str(s) => s.trim().parse::<u16>().ok().filter(|&n| n > 0),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Stm32DataPin {
    position: Stm32PinPosition,
    #[serde(default)]
    signals: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Stm32DataCore {
    #[serde(default)]
    name: String,
    #[serde(default)]
    peripherals: Vec<Stm32DataPeripheral>,
}

#[derive(Debug, Deserialize)]
struct Stm32DataPeripheral {
    name: String,
    #[serde(default)]
    address: Option<u64>,
    #[serde(default)]
    pins: Vec<Stm32DataPeripheralPin>,
}

#[derive(Debug, Deserialize)]
struct Stm32DataPeripheralPin {
    pin: String,
    signal: String,
}

fn is_stm32_gpio_name(sig: &str) -> bool {
    let bytes = sig.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'P' {
        return false;
    }
    let port = bytes[1];
    if !port.is_ascii_uppercase() || port > b'K' {
        return false;
    }
    bytes[2..].iter().all(|b| b.is_ascii_digit())
}

fn classify_fixed_pin_role(name: &str) -> PinRole {
    let upper = name.to_ascii_uppercase();
    if upper.contains("NRST")
        || upper == "RST"
        || upper == "RESET"
        || upper == "RUN"
        || upper == "CHIP_EN"
        || upper == "CHIP_PU"
        || upper == "MCLR"
    {
        return PinRole::Reset;
    }
    if upper.starts_with("VDD")
        || upper.starts_with("VSS")
        || upper.starts_with("VBAT")
        || upper.starts_with("VCAP")
        || upper.starts_with("VREF")
        || upper.starts_with("VREG")
        || upper.starts_with("IOVDD")
        || upper.starts_with("DVDD")
        || upper.starts_with("AVDD")
        || upper.starts_with("ADC_AVDD")
        || upper.starts_with("USB_VDD")
        || upper.starts_with("VCC")
        || upper.starts_with("AVCC")
        || upper.starts_with("DVCC")
        || upper.starts_with("DVSS")
        || upper.starts_with("AVSS")
        || upper == "GND"
        || upper == "AREF"
    {
        return PinRole::Power;
    }
    PinRole::System
}

fn map_stm32_core_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cm0" => "Cortex-M0".to_string(),
        "cm0p" | "cm0+" => "Cortex-M0+".to_string(),
        "cm3" => "Cortex-M3".to_string(),
        "cm4" => "Cortex-M4".to_string(),
        "cm7" => "Cortex-M7".to_string(),
        "cm33" => "Cortex-M33".to_string(),
        "cm55" => "Cortex-M55".to_string(),
        "" => "Cortex-M".to_string(),
        other => other.to_string(),
    }
}

fn clock_spec_for_stm32_family(name_or_family: &str) -> ClockTreeSpec {
    let upper = name_or_family.to_ascii_uppercase();
    if upper.starts_with("STM32H7") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 64,
            default_hse_mhz: 25,
            max_sysclk_mhz: 480,
            max_apb1_mhz: 120,
            max_apb2_mhz: 120,
            pll_m_range: (1, 16),
            pll_n_range: (8, 512),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32H5") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 64,
            default_hse_mhz: 25,
            max_sysclk_mhz: 250,
            max_apb1_mhz: 250,
            max_apb2_mhz: 250,
            pll_m_range: (1, 16),
            pll_n_range: (8, 256),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32F7") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 216,
            max_apb1_mhz: 54,
            max_apb2_mhz: 108,
            pll_m_range: (2, 16),
            pll_n_range: (50, 432),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32G4") || upper.starts_with("STM32U5") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 170,
            max_apb1_mhz: 170,
            max_apb2_mhz: 170,
            pll_m_range: (1, 8),
            pll_n_range: (8, 127),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32F4") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 168,
            max_apb1_mhz: 42,
            max_apb2_mhz: 84,
            pll_m_range: (2, 16),
            pll_n_range: (50, 432),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32C5") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 144,
            max_apb1_mhz: 144,
            max_apb2_mhz: 144,
            pll_m_range: (1, 8),
            pll_n_range: (8, 128),
            pll_p_options: vec![1, 2, 4],
        }
    } else if upper.starts_with("STM32L4") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 80,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 8),
            pll_n_range: (8, 86),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32F1") || upper.starts_with("STM32F3") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 8,
            default_hse_mhz: 8,
            max_sysclk_mhz: 72,
            max_apb1_mhz: 36,
            max_apb2_mhz: 72,
            pll_m_range: (1, 2),
            pll_n_range: (2, 16),
            pll_p_options: vec![1],
        }
    } else if upper.starts_with("STM32G0") || upper.starts_with("STM32WB") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 64,
            max_apb1_mhz: 64,
            max_apb2_mhz: 64,
            pll_m_range: (1, 8),
            pll_n_range: (8, 86),
            pll_p_options: vec![2, 4, 6, 8],
        }
    } else if upper.starts_with("STM32F0") || upper.starts_with("STM32C0") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 8,
            default_hse_mhz: 8,
            max_sysclk_mhz: 48,
            max_apb1_mhz: 48,
            max_apb2_mhz: 48,
            pll_m_range: (1, 2),
            pll_n_range: (2, 16),
            pll_p_options: vec![1, 2],
        }
    } else if upper.starts_with("STM32L0") {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 32,
            max_apb1_mhz: 32,
            max_apb2_mhz: 32,
            pll_m_range: (1, 2),
            pll_n_range: (3, 12),
            pll_p_options: vec![2, 3, 4],
        }
    } else {
        ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 84,
            max_apb1_mhz: 42,
            max_apb2_mhz: 84,
            pll_m_range: (1, 8),
            pll_n_range: (8, 128),
            pll_p_options: vec![2, 4, 6, 8],
        }
    }
}

fn is_quad_flat_package(pkg: &str) -> bool {
    let u = pkg.to_ascii_uppercase();
    u.contains("LQFP")
        || u.contains("QFN")
        || u.contains("UFQFPN")
        || u.contains("VFQFPN")
        || u.contains("TQFP")
}

/// Import an Embassy `stm32-data-generated` chip JSON document into a [`ChipPinoutSpec`].
///
/// Maps numeric package pins counter-clockwise onto [`PinSide::Left`], [`PinSide::Bottom`],
/// [`PinSide::Right`], and [`PinSide::Top`], merges alternate functions from `cores[*].peripherals`,
/// and tags the resulting spec as [`PinoutProvenance::ExactPack`].
pub fn import_stm32_data_json(
    json_str: &str,
    package_filter: Option<&str>,
) -> Result<ChipPinoutSpec> {
    let chip: Stm32DataChip = serde_json::from_str(json_str)?;
    if chip.packages.is_empty() {
        return Err(AppError::ChipPack(format!(
            "stm32-data chip '{}' has no packages",
            chip.name
        )));
    }

    let selected_pkg = if let Some(filter) = package_filter {
        let f_lower = filter.trim().to_ascii_lowercase();
        chip.packages
            .iter()
            .find(|p| {
                p.package.to_ascii_lowercase() == f_lower
                    || p.name.to_ascii_lowercase() == f_lower
                    || p.package.to_ascii_lowercase().contains(&f_lower)
            })
            .ok_or_else(|| {
                AppError::ChipPack(format!(
                    "no package matching '{filter}' in stm32-data chip '{}'",
                    chip.name
                ))
            })?
    } else {
        chip.packages
            .iter()
            .find(|p| {
                is_quad_flat_package(&p.package)
                    && p.pins
                        .iter()
                        .any(|pin| pin.position.as_pin_number().is_some())
            })
            .or_else(|| {
                chip.packages.iter().find(|p| {
                    p.pins
                        .iter()
                        .any(|pin| pin.position.as_pin_number().is_some())
                })
            })
            .ok_or_else(|| {
                AppError::ChipPack(format!(
                    "no numeric-pin package found in stm32-data chip '{}'",
                    chip.name
                ))
            })?
    };

    // Collect peripheral alternate functions per GPIO pin from cores[*].peripherals.
    let mut af_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut rcc_addr: Option<u64> = None;
    for core in &chip.cores {
        for periph in &core.peripherals {
            if periph.name.eq_ignore_ascii_case("RCC") && rcc_addr.is_none() {
                rcc_addr = periph.address;
            }
            for pp in &periph.pins {
                let func = format!("{}_{}", periph.name, pp.signal);
                let list = af_map.entry(pp.pin.clone()).or_default();
                if !list.contains(&func) {
                    list.push(func);
                }
            }
        }
    }

    // Extract numeric pins and sort ascending by physical pin number.
    let mut numeric_pins: Vec<(u16, &[String])> = selected_pkg
        .pins
        .iter()
        .filter_map(|p| {
            p.position
                .as_pin_number()
                .map(|n| (n, p.signals.as_slice()))
        })
        .collect();
    if numeric_pins.is_empty() {
        return Err(AppError::ChipPack(format!(
            "package '{}' in '{}' has no numeric pin positions",
            selected_pkg.package, chip.name
        )));
    }
    numeric_pins.sort_by_key(|(n, _)| *n);
    numeric_pins.dedup_by_key(|(n, _)| *n);

    let max_pin = numeric_pins.last().map(|(n, _)| *n).unwrap_or(1) as usize;
    let per_side = max_pin.div_ceil(4).max(1);

    let mut name_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut pins = Vec::with_capacity(numeric_pins.len());

    for (number, signals) in numeric_pins {
        let side = match ((number - 1) as usize) / per_side {
            0 => PinSide::Left,
            1 => PinSide::Bottom,
            2 => PinSide::Right,
            _ => PinSide::Top,
        };

        let first_sig = signals.first().map(String::as_str).unwrap_or("");
        if is_stm32_gpio_name(first_sig) {
            let mut functions = af_map.get(first_sig).cloned().unwrap_or_default();
            for extra in signals.iter().skip(1) {
                if !functions.contains(extra) {
                    functions.push(extra.clone());
                }
            }
            if first_sig == "PA13" && !functions.iter().any(|f| f == "SWDIO") {
                functions.insert(0, "SWDIO".to_string());
            } else if first_sig == "PA14" && !functions.iter().any(|f| f == "SWCLK") {
                functions.insert(0, "SWCLK".to_string());
            }
            for std_fn in ["GPIO_Output", "GPIO_Input", "Analog"] {
                if !functions.iter().any(|f| f == std_fn) {
                    functions.push(std_fn.to_string());
                }
            }
            pins.push(PinDef {
                number,
                name: first_sig.to_string(),
                side,
                fixed_role: None,
                functions,
            });
        } else {
            let base_name = if signals.is_empty() {
                format!("PIN{number}")
            } else {
                signals.join("-")
            };
            let count = name_counts.entry(base_name.clone()).or_insert(0);
            *count += 1;
            let unique_name = if *count == 1 {
                base_name.clone()
            } else {
                format!("{base_name}_{}", *count)
            };
            let role = classify_fixed_pin_role(&base_name);
            pins.push(PinDef {
                number,
                name: unique_name,
                side,
                fixed_role: Some(role),
                functions: Vec::new(),
            });
        }
    }

    let core = chip
        .cores
        .first()
        .map(|c| map_stm32_core_name(&c.name))
        .unwrap_or_else(|| "Cortex-M".to_string());
    let family_key = chip.family.as_deref().unwrap_or(&chip.name);
    let clock = clock_spec_for_stm32_family(family_key);
    let rcc_comment = match rcc_addr {
        Some(addr) => format!(
            "Imported from stm32-data ({}): RCC @ 0x{:08X}",
            chip.name, addr
        ),
        None => format!("Imported from stm32-data ({})", chip.name),
    };

    Ok(ChipPinoutSpec {
        board_id: chip.name.to_ascii_lowercase(),
        mcu: chip.name,
        core,
        package: selected_pkg.package.clone(),
        pins,
        clock,
        rcc_gpio_base_comment: rcc_comment,
        provenance: PinoutProvenance::ExactPack,
    })
}

// ---------------------------------------------------------------------------
// Board Resolution & Multi-Vendor Built-in Specs
// ---------------------------------------------------------------------------

/// Built-in curated chip specs for instant Pinout & Clock Tree editing across major MCU families.
pub fn builtin_chip_specs() -> Vec<ChipPinoutSpec> {
    vec![
        baudpico_stm32c532_spec(),
        bluepill_stm32f103c8_spec(),
        esp32_c3_spec(),
        esp32_s3_spec(),
        rp2040_spec(),
        esp32_spec(),
        esp32_c6_spec(),
        esp8266_spec(),
        rp2350_spec(),
        atmega328p_spec(),
        ch32v003_spec(),
        nrf52840_spec(),
        mcs51_stc_spec(),
    ]
}

fn match_builtin_spec(board_id: &str, mcu: Option<&str>) -> Option<ChipPinoutSpec> {
    let b_raw = board_id
        .rsplit('/')
        .next()
        .unwrap_or(board_id)
        .to_ascii_lowercase();
    let b_compact = compact_key(board_id);
    let m_compact = mcu.map(compact_key).unwrap_or_default();

    let has = |needle: &str| b_compact.contains(needle) || m_compact.contains(needle);

    if has("c532") || has("baudpico") {
        return Some(baudpico_stm32c532_spec());
    }
    if has("stm32f103c8") || has("stm32f103cb") || b_raw.contains("bluepill") {
        return Some(bluepill_stm32f103c8_spec());
    }
    if has("esp32s3") {
        return Some(esp32_s3_spec());
    }
    if has("esp32c3") {
        return Some(esp32_c3_spec());
    }
    if has("esp32c6") {
        return Some(esp32_c6_spec());
    }
    if has("esp8266") {
        return Some(esp8266_spec());
    }
    // Plain ESP32 (avoid matching ESP32-S2/C2/H2/P4 which belong to family synthesis).
    if m_compact == "esp32" || (m_compact.is_empty() && b_compact == "esp32") {
        return Some(esp32_spec());
    }
    if has("rp2350") {
        return Some(rp2350_spec());
    }
    if has("rp2040") || b_raw == "pico" || b_raw == "rpipico" {
        return Some(rp2040_spec());
    }
    if has("atmega328") || b_raw == "uno" || b_raw == "nanoatmega328" {
        return Some(atmega328p_spec());
    }
    if has("ch32v003") {
        return Some(ch32v003_spec());
    }
    if has("nrf52840") {
        return Some(nrf52840_spec());
    }
    if has("stc89c52") || has("stc89c51") || has("at89c51") || has("at89c52") {
        return Some(mcs51_stc_spec());
    }
    None
}

/// Resolve an exact [`ChipPinoutSpec`] from `~/.ravom/packs/` first, then built-in specs.
///
/// Returns `None` when no exact Chip Pack or built-in spec matches `board_id` / `mcu`.
pub fn try_chip_spec_for_board(board_id: &str, mcu: Option<&str>) -> Option<ChipPinoutSpec> {
    if let Some(m) = mcu {
        if let Some(pack) = load_chip_pack(m) {
            return Some(pack);
        }
    }
    if let Some(pack) = load_chip_pack(board_id) {
        return Some(pack);
    }
    match_builtin_spec(board_id, mcu)
}

/// Resolve a [`ChipPinoutSpec`] for any [`ChipDescriptor`].
///
/// Resolution order:
/// 1. Installed user Chip Pack in `~/.ravom/packs/` ([`PinoutProvenance::ExactPack`])
/// 2. Curated built-in exact spec ([`PinoutProvenance::BuiltinExact`])
/// 3. Deterministic family synthesis ([`PinoutProvenance::FamilyProfile`])
pub fn chip_spec_for_descriptor(board: &ChipDescriptor) -> ChipPinoutSpec {
    if let Some(spec) = try_chip_spec_for_board(&board.id, Some(&board.mcu)) {
        return spec;
    }
    if let Some(pack) = load_chip_pack(&board.qualified_id()) {
        return pack;
    }
    synthesize_board_pinout(board)
}

/// Resolve a [`ChipPinoutSpec`] directly from an MCU part number and optional family hint.
pub fn resolve_chip_spec(part: &str, family: Option<&str>) -> ChipPinoutSpec {
    if let Some(spec) = try_chip_spec_for_board(part, Some(part)) {
        return spec;
    }
    if let Some(fam) = family {
        if let Some(spec) = try_chip_spec_for_board(fam, Some(part)) {
            return spec;
        }
    }
    let desc = ChipDescriptor::from_mcu(part, family);
    chip_spec_for_descriptor(&desc)
}

/// Return all configurable pin names on `spec` that support the requested peripheral `signal`.
pub fn find_pins_for_signal(spec: &ChipPinoutSpec, signal: &str) -> Vec<String> {
    let sig_upper = signal.trim().to_ascii_uppercase();
    spec.pins
        .iter()
        .filter(|p| {
            p.fixed_role.is_none()
                && p.functions
                    .iter()
                    .any(|f| f.to_ascii_uppercase() == sig_upper)
        })
        .map(|p| p.name.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Deterministic Family Pinout Synthesizer (100% Registry Coverage)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SynthFamily {
    Stm32Like,
    Esp32,
    Rp,
    Avr,
    Mcs51,
    Nrf,
    Pic,
    Msp430,
    GenericGpio,
}

fn detect_synth_family(board: &ChipDescriptor) -> SynthFamily {
    let plat = board.platform.to_ascii_lowercase();
    let mcu = board.mcu.to_ascii_lowercase();

    if plat == "ststm32"
        || plat == "gd32"
        || plat == "puya"
        || plat == "ch32v"
        || plat == "ststm8"
        || plat == "atmelsam"
        || plat == "freescalekinetis"
        || plat == "nxplpc"
        || plat == "nxpimxrt"
        || plat == "renesas-ra"
        || plat == "siliconlabsefm32"
        || plat == "maxim32"
        || plat == "titiva"
        || plat == "teensy"
        || mcu.starts_with("stm32")
        || mcu.starts_with("gd32")
        || mcu.starts_with("ch32")
    {
        return SynthFamily::Stm32Like;
    }
    if plat == "espressif32" || plat == "espressif8266" || mcu.starts_with("esp") {
        return SynthFamily::Esp32;
    }
    if plat.starts_with("raspberrypi") || mcu.starts_with("rp2") {
        return SynthFamily::Rp;
    }
    if plat == "atmelavr"
        || plat == "atmelmegaavr"
        || mcu.starts_with("atmega")
        || mcu.starts_with("attiny")
    {
        return SynthFamily::Avr;
    }
    if plat == "intel_mcs51" || mcu.starts_with("stc") || mcu.starts_with("at89") {
        return SynthFamily::Mcs51;
    }
    if plat == "nordicnrf51" || plat == "nordicnrf52" || mcu.starts_with("nrf5") {
        return SynthFamily::Nrf;
    }
    if plat == "microchippic32"
        || mcu.starts_with("pic")
        || mcu.starts_with("32mx")
        || mcu.starts_with("32mz")
    {
        return SynthFamily::Pic;
    }
    if plat == "timsp430" || mcu.starts_with("msp430") {
        return SynthFamily::Msp430;
    }
    SynthFamily::GenericGpio
}

fn infer_stm32_pin_count(mcu_upper: &str) -> (u16, &'static str) {
    // Standard STM32/GD32/CH32/PY32 part number pin-code letter (e.g. STM32F407VG -> V = 100 -> cap 64).
    let rest = mcu_upper
        .strip_prefix("STM32")
        .or_else(|| mcu_upper.strip_prefix("GD32"))
        .or_else(|| mcu_upper.strip_prefix("CH32V"))
        .or_else(|| mcu_upper.strip_prefix("CH32X"))
        .or_else(|| mcu_upper.strip_prefix("PY32"));
    if let Some(tail) = rest {
        // Skip family+line prefix (typically 4 chars like F407 or G431 or 003).
        let chars: Vec<char> = tail.chars().collect();
        let code_idx = if chars.len() >= 5 && chars[0].is_ascii_alphabetic() {
            4
        } else if chars.len() >= 4 && chars[0].is_ascii_digit() {
            3
        } else {
            usize::MAX
        };
        if let Some(&pin_code) = chars.get(code_idx) {
            return match pin_code {
                'F' | 'J' => (20, "TSSOP20"),
                'K' | 'G' => (32, "LQFP32"),
                'T' => (36, "QFN32"),
                'C' | 'U' => (48, "LQFP48"),
                'R' | 'M' | 'V' | 'Z' | 'I' | 'B' | 'N' | 'A' | 'Q' => (64, "LQFP64"),
                _ => (48, "LQFP48"),
            };
        }
    }
    (48, "LQFP48")
}

fn infer_synth_package(board: &ChipDescriptor, family: SynthFamily) -> (u16, &'static str) {
    let mcu_upper = board.mcu.to_ascii_uppercase();
    match family {
        SynthFamily::Stm32Like => {
            if mcu_upper.starts_with("STM32")
                || mcu_upper.starts_with("GD32")
                || mcu_upper.starts_with("CH32")
                || mcu_upper.starts_with("PY32")
            {
                infer_stm32_pin_count(&mcu_upper)
            } else if board.platform == "ststm8" {
                (32, "LQFP32")
            } else if board.platform == "nxpimxrt" || board.platform == "teensy" {
                (64, "LQFP64")
            } else {
                (48, "LQFP48")
            }
        }
        SynthFamily::Esp32 => {
            if mcu_upper.contains("S2") || mcu_upper.contains("S3") || mcu_upper.contains("P4") {
                (56, "QFN56")
            } else if mcu_upper.contains("C2")
                || mcu_upper.contains("C3")
                || mcu_upper.contains("C6")
                || mcu_upper.contains("H2")
                || mcu_upper.contains("8266")
            {
                (32, "QFN32")
            } else {
                (48, "QFN48")
            }
        }
        SynthFamily::Rp => {
            if mcu_upper.contains("2350") {
                (60, "QFN60")
            } else {
                (56, "QFN56")
            }
        }
        SynthFamily::Avr => {
            if mcu_upper.contains("2560")
                || mcu_upper.contains("1280")
                || mcu_upper.contains("1284")
                || mcu_upper.contains("4809")
                || mcu_upper.contains("32U4")
            {
                (44, "TQFP44")
            } else if mcu_upper.contains("ATTINY") {
                (20, "QFN20")
            } else {
                (32, "TQFP32")
            }
        }
        SynthFamily::Mcs51 => (44, "LQFP44"),
        SynthFamily::Nrf => (48, "QFN48"),
        SynthFamily::Pic => (48, "TQFP48"),
        SynthFamily::Msp430 => (32, "VQFN32"),
        SynthFamily::GenericGpio => (48, "QFN48"),
    }
}

fn infer_synth_core(board: &ChipDescriptor, family: SynthFamily) -> String {
    if let Some(cpu) = &board.cpu {
        let c = cpu.trim();
        if !c.is_empty() {
            return match c.to_ascii_lowercase().as_str() {
                "cortex-m0" => "Cortex-M0".to_string(),
                "cortex-m0plus" | "cortex-m0+" => "Cortex-M0+".to_string(),
                "cortex-m3" => "Cortex-M3".to_string(),
                "cortex-m4" => "Cortex-M4".to_string(),
                "cortex-m7" => "Cortex-M7".to_string(),
                "cortex-m23" => "Cortex-M23".to_string(),
                "cortex-m33" => "Cortex-M33".to_string(),
                _ => c.to_string(),
            };
        }
    }
    if let Some(rt) = &board.rust_target {
        if rt.starts_with("thumbv6m") {
            return "Cortex-M0+".to_string();
        }
        if rt.starts_with("thumbv7m") {
            return "Cortex-M3".to_string();
        }
        if rt.starts_with("thumbv7em") {
            return "Cortex-M4F".to_string();
        }
        if rt.starts_with("thumbv8m") {
            return "Cortex-M33".to_string();
        }
        if rt.starts_with("riscv32") {
            return "RISC-V 32-bit".to_string();
        }
        if rt.starts_with("riscv64") {
            return "RISC-V 64-bit".to_string();
        }
        if rt.starts_with("xtensa") {
            return "Xtensa".to_string();
        }
        if rt.starts_with("aarch64") {
            return "ARM64".to_string();
        }
    }
    match family {
        SynthFamily::Stm32Like => {
            if board.platform == "ch32v" {
                "QingKe RISC-V".to_string()
            } else if board.platform == "ststm8" {
                "STM8 8-bit".to_string()
            } else {
                "Cortex-M".to_string()
            }
        }
        SynthFamily::Esp32 => "Xtensa / RISC-V".to_string(),
        SynthFamily::Rp => "Cortex-M0+".to_string(),
        SynthFamily::Avr => "AVR 8-bit".to_string(),
        SynthFamily::Mcs51 => "8051 8-bit".to_string(),
        SynthFamily::Nrf => "Cortex-M4F".to_string(),
        SynthFamily::Pic => "MIPS32".to_string(),
        SynthFamily::Msp430 => "MSP430 16-bit".to_string(),
        SynthFamily::GenericGpio => board.platform.clone(),
    }
}

fn infer_synth_clock(board: &ChipDescriptor, family: SynthFamily) -> ClockTreeSpec {
    let mcu_upper = board.mcu.to_ascii_uppercase();
    if mcu_upper.starts_with("STM32") {
        return clock_spec_for_stm32_family(&mcu_upper);
    }
    match family {
        SynthFamily::Stm32Like => {
            if board.platform == "nxpimxrt" || board.platform == "teensy" {
                ClockTreeSpec {
                    topology: ClockTopology::Stm32Arm,
                    hsi_mhz: 24,
                    default_hse_mhz: 24,
                    max_sysclk_mhz: 600,
                    max_apb1_mhz: 150,
                    max_apb2_mhz: 150,
                    pll_m_range: (1, 4),
                    pll_n_range: (12, 50),
                    pll_p_options: vec![1, 2, 4],
                }
            } else if board.platform == "ststm8" {
                ClockTreeSpec {
                    topology: ClockTopology::AvrMcs51,
                    hsi_mhz: 16,
                    default_hse_mhz: 16,
                    max_sysclk_mhz: 16,
                    max_apb1_mhz: 16,
                    max_apb2_mhz: 16,
                    pll_m_range: (1, 1),
                    pll_n_range: (1, 1),
                    pll_p_options: vec![1],
                }
            } else {
                ClockTreeSpec {
                    topology: ClockTopology::Stm32Arm,
                    hsi_mhz: 16,
                    default_hse_mhz: 8,
                    max_sysclk_mhz: 120,
                    max_apb1_mhz: 60,
                    max_apb2_mhz: 120,
                    pll_m_range: (1, 8),
                    pll_n_range: (8, 128),
                    pll_p_options: vec![2, 4],
                }
            }
        }
        SynthFamily::Esp32 => ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 20,
            default_hse_mhz: 40,
            max_sysclk_mhz: if mcu_upper.contains("C2") || mcu_upper.contains("H2") {
                120
            } else if mcu_upper.contains("C3")
                || mcu_upper.contains("C6")
                || mcu_upper.contains("8266")
            {
                160
            } else {
                240
            },
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (4, 24),
            pll_p_options: vec![1, 2, 4],
        },
        SynthFamily::Rp => ClockTreeSpec {
            topology: ClockTopology::Rp2xxx,
            hsi_mhz: 6,
            default_hse_mhz: 12,
            max_sysclk_mhz: if mcu_upper.contains("2350") { 150 } else { 133 },
            max_apb1_mhz: if mcu_upper.contains("2350") { 150 } else { 133 },
            max_apb2_mhz: if mcu_upper.contains("2350") { 150 } else { 133 },
            pll_m_range: (1, 6),
            pll_n_range: (16, 160),
            pll_p_options: vec![1, 2, 4, 6, 12],
        },
        SynthFamily::Avr => ClockTreeSpec {
            topology: ClockTopology::AvrMcs51,
            hsi_mhz: 8,
            default_hse_mhz: 16,
            max_sysclk_mhz: 20,
            max_apb1_mhz: 20,
            max_apb2_mhz: 20,
            pll_m_range: (1, 2),
            pll_n_range: (1, 4),
            pll_p_options: vec![1, 2],
        },
        SynthFamily::Mcs51 => ClockTreeSpec {
            topology: ClockTopology::AvrMcs51,
            hsi_mhz: 12,
            default_hse_mhz: 12,
            max_sysclk_mhz: 24,
            max_apb1_mhz: 24,
            max_apb2_mhz: 24,
            pll_m_range: (1, 2),
            pll_n_range: (1, 4),
            pll_p_options: vec![1, 2],
        },
        SynthFamily::Nrf => ClockTreeSpec {
            topology: ClockTopology::NordicHfLf,
            hsi_mhz: 64,
            default_hse_mhz: 32,
            max_sysclk_mhz: 64,
            max_apb1_mhz: 64,
            max_apb2_mhz: 64,
            pll_m_range: (1, 2),
            pll_n_range: (2, 4),
            pll_p_options: vec![1, 2],
        },
        SynthFamily::Pic => ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 8,
            default_hse_mhz: 8,
            max_sysclk_mhz: 80,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (10, 40),
            pll_p_options: vec![1, 2, 4],
        },
        SynthFamily::Msp430 => ClockTreeSpec {
            topology: ClockTopology::AvrMcs51,
            hsi_mhz: 8,
            default_hse_mhz: 16,
            max_sysclk_mhz: 16,
            max_apb1_mhz: 16,
            max_apb2_mhz: 16,
            pll_m_range: (1, 2),
            pll_n_range: (1, 4),
            pll_p_options: vec![1, 2],
        },
        SynthFamily::GenericGpio => ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 24,
            max_sysclk_mhz: 120,
            max_apb1_mhz: 60,
            max_apb2_mhz: 120,
            pll_m_range: (1, 4),
            pll_n_range: (4, 32),
            pll_p_options: vec![1, 2, 4],
        },
    }
}

fn synth_gpio_name(family: SynthFamily, idx: usize) -> String {
    match family {
        SynthFamily::Stm32Like => {
            let port = (b'A' + (idx / 16) as u8) as char;
            let bit = idx % 16;
            format!("P{port}{bit}")
        }
        SynthFamily::Avr => {
            const PORTS: [char; 8] = ['B', 'C', 'D', 'A', 'E', 'F', 'G', 'H'];
            let port = PORTS[(idx / 8) % PORTS.len()];
            let bit = idx % 8;
            format!("P{port}{bit}")
        }
        SynthFamily::Mcs51 => {
            let port = idx / 8;
            let bit = idx % 8;
            format!("P{port}.{bit}")
        }
        SynthFamily::Nrf => {
            let port = idx / 32;
            let bit = idx % 32;
            format!("P{port}.{bit:02}")
        }
        SynthFamily::Pic => {
            let port = (b'A' + (idx / 16) as u8) as char;
            let bit = idx % 16;
            format!("R{port}{bit}")
        }
        SynthFamily::Msp430 => {
            let port = (idx / 8) + 1;
            let bit = idx % 8;
            format!("P{port}.{bit}")
        }
        SynthFamily::Esp32 | SynthFamily::Rp | SynthFamily::GenericGpio => format!("GPIO{idx}"),
    }
}

fn synth_gpio_functions(family: SynthFamily, idx: usize, name: &str) -> Vec<String> {
    let mut fns = Vec::new();
    match (family, idx) {
        (_, 0) => fns.push("UART0_TX".to_string()),
        (_, 1) => fns.push("UART0_RX".to_string()),
        (_, 2) => fns.push("SPI0_SCK".to_string()),
        (_, 3) => fns.push("SPI0_MISO".to_string()),
        (_, 4) => fns.push("SPI0_MOSI".to_string()),
        (_, 5) => fns.push("I2C0_SCL".to_string()),
        (_, 6) => fns.push("I2C0_SDA".to_string()),
        (SynthFamily::Stm32Like, _) if name == "PA13" => fns.push("SWDIO".to_string()),
        (SynthFamily::Stm32Like, _) if name == "PA14" => fns.push("SWCLK".to_string()),
        _ => {}
    }
    fns.push("GPIO_Output".to_string());
    fns.push("GPIO_Input".to_string());
    fns.push("Analog".to_string());
    fns
}

/// Deterministically synthesize a 4-sided symmetric [`ChipPinoutSpec`] for any [`ChipDescriptor`].
///
/// Always tagged [`PinoutProvenance::FamilyProfile`] so consumers clearly distinguish synthesized
/// family layouts from exact physical Chip Packs.
pub fn synthesize_board_pinout(board: &ChipDescriptor) -> ChipPinoutSpec {
    let family = detect_synth_family(board);
    let (pin_count, package) = infer_synth_package(board, family);
    let per_side = (pin_count / 4) as usize;
    let core = infer_synth_core(board, family);
    let clock = infer_synth_clock(board, family);

    let (pwr_hi, pwr_lo, rst_name, osc_in, osc_out, boot_name) = match family {
        SynthFamily::Avr | SynthFamily::Mcs51 => ("VCC", "GND", "RESET", "XTAL1", "XTAL2", "AREF"),
        SynthFamily::Esp32 => ("VDD3P3", "GND", "CHIP_EN", "XTAL_P", "XTAL_N", "BOOT"),
        SynthFamily::Rp => ("IOVDD", "DVDD", "RUN", "XIN", "XOUT", "SWDIO"),
        SynthFamily::Nrf => ("VDD", "VSS", "RESET", "XC1", "XC2", "SWDIO"),
        SynthFamily::Pic => ("VDD", "VSS", "MCLR", "OSC1", "OSC2", "PGD"),
        SynthFamily::Msp430 => ("DVCC", "DVSS", "RST", "XIN", "XOUT", "TEST"),
        SynthFamily::Stm32Like | SynthFamily::GenericGpio => {
            ("VDD", "VSS", "NRST", "OSC_IN", "OSC_OUT", "BOOT0")
        }
    };

    let mut pins = Vec::with_capacity(pin_count as usize);
    let mut gpio_idx = 0usize;
    let mut vdd_idx = 0usize;
    let mut vss_idx = 0usize;

    for num in 1..=pin_count {
        let side = match ((num - 1) as usize) / per_side {
            0 => PinSide::Left,
            1 => PinSide::Bottom,
            2 => PinSide::Right,
            _ => PinSide::Top,
        };
        let pos_in_side = ((num - 1) as usize) % per_side;

        let pin = if side == PinSide::Left && pos_in_side == 0 {
            vdd_idx += 1;
            fixed_pin(num, &format!("{pwr_hi}_{vdd_idx}"), side, PinRole::Power)
        } else if side == PinSide::Left && pos_in_side == 1 {
            fixed_pin(num, rst_name, side, PinRole::Reset)
        } else if side == PinSide::Left && pos_in_side == 2 {
            fixed_pin(num, osc_in, side, PinRole::System)
        } else if side == PinSide::Left && pos_in_side == 3 {
            fixed_pin(num, osc_out, side, PinRole::System)
        } else if side == PinSide::Bottom && pos_in_side == per_side - 2 {
            vss_idx += 1;
            fixed_pin(num, &format!("{pwr_lo}_{vss_idx}"), side, PinRole::Power)
        } else if side == PinSide::Bottom && pos_in_side == per_side - 1 {
            vdd_idx += 1;
            fixed_pin(num, &format!("{pwr_hi}_{vdd_idx}"), side, PinRole::Power)
        } else if side == PinSide::Right && pos_in_side == per_side - 2 {
            vss_idx += 1;
            fixed_pin(num, &format!("{pwr_lo}_{vss_idx}"), side, PinRole::Power)
        } else if side == PinSide::Right && pos_in_side == per_side - 1 {
            vdd_idx += 1;
            fixed_pin(num, &format!("{pwr_hi}_{vdd_idx}"), side, PinRole::Power)
        } else if side == PinSide::Top && pos_in_side == per_side - 3 && per_side >= 5 {
            fixed_pin(num, boot_name, side, PinRole::System)
        } else if side == PinSide::Top && pos_in_side == per_side - 2 {
            vss_idx += 1;
            fixed_pin(num, &format!("{pwr_lo}_{vss_idx}"), side, PinRole::Power)
        } else if side == PinSide::Top && pos_in_side == per_side - 1 {
            vdd_idx += 1;
            fixed_pin(num, &format!("{pwr_hi}_{vdd_idx}"), side, PinRole::Power)
        } else {
            let name = synth_gpio_name(family, gpio_idx);
            let funcs = synth_gpio_functions(family, gpio_idx, &name);
            gpio_idx += 1;
            PinDef {
                number: num,
                name,
                side,
                fixed_role: None,
                functions: funcs,
            }
        };
        pins.push(pin);
    }

    ChipPinoutSpec {
        board_id: board.id.clone(),
        mcu: board.mcu.clone(),
        core,
        package: package.to_string(),
        pins,
        clock,
        rcc_gpio_base_comment: format!(
            "Synthesized family profile for {} ({}/{}) — install a JSON Chip Pack in ~/.ravom/packs/ for exact datasheet pinouts",
            board.mcu, board.platform, board.id
        ),
        provenance: PinoutProvenance::FamilyProfile,
    }
}

// ---------------------------------------------------------------------------
// Default Config, Persistence & Codegen
// ---------------------------------------------------------------------------

/// Build the default starter [`ChipConfig`] for a given [`ChipPinoutSpec`].
pub fn default_chip_config(spec: &ChipPinoutSpec) -> ChipConfig {
    let mut pins = BTreeMap::new();
    let pin_set: BTreeSet<&str> = spec
        .pins
        .iter()
        .filter(|p| p.fixed_role.is_none())
        .map(|p| p.name.as_str())
        .collect();

    let mut insert_if_present = |pin: &str, function: &str, label: &str| {
        if pin_set.contains(pin) {
            pins.insert(
                pin.to_string(),
                PinAssignment {
                    function: function.to_string(),
                    label: label.to_string(),
                },
            );
        }
    };

    let mcu_lower = compact_key(&spec.mcu);
    if spec.board_id == "baudpico_stm32c532" || mcu_lower.contains("c532") {
        insert_if_present("PE2", "GPIO_Output", "LED_BLUE");
        insert_if_present("PA2", "USART2_TX", "STLINK_TX");
        insert_if_present("PA3", "USART2_RX", "STLINK_RX");
        insert_if_present("PA13", "SWDIO", "SWD");
        insert_if_present("PA14", "SWCLK", "SWD");
    } else if mcu_lower.contains("esp32c3") || mcu_lower.contains("esp32c6") {
        insert_if_present("GPIO8", "GPIO_Output", "LED_RGB");
        insert_if_present("GPIO21", "UART0_TX", "UART_TX");
        insert_if_present("GPIO20", "UART0_RX", "UART_RX");
        insert_if_present("GPIO18", "USB_D-", "USB");
        insert_if_present("GPIO19", "USB_D+", "USB");
    } else if mcu_lower.contains("esp32s3") {
        insert_if_present("GPIO48", "GPIO_Output", "RGB_LED");
        insert_if_present("GPIO43", "UART0_TX", "UART_TX");
        insert_if_present("GPIO44", "UART0_RX", "UART_RX");
        insert_if_present("GPIO19", "USB_D-", "USB");
        insert_if_present("GPIO20", "USB_D+", "USB");
    } else if mcu_lower.contains("rp2040") || mcu_lower.contains("rp2350") {
        insert_if_present("GPIO25", "GPIO_Output", "LED_BUILTIN");
        insert_if_present("GPIO0", "UART0_TX", "UART0_TX");
        insert_if_present("GPIO1", "UART0_RX", "UART0_RX");
    } else if mcu_lower.contains("atmega328") {
        insert_if_present("PB5", "GPIO_Output", "LED_BUILTIN");
        insert_if_present("PD1", "UART0_TX", "UART_TX");
        insert_if_present("PD0", "UART0_RX", "UART_RX");
    } else {
        insert_if_present("PC13", "GPIO_Output", "LED_BUILTIN");
        insert_if_present("PA9", "USART1_TX", "UART_TX");
        insert_if_present("PA10", "USART1_RX", "UART_RX");
        insert_if_present("PA13", "SWDIO", "SWD");
        insert_if_present("PA14", "SWCLK", "SWD");
    }

    let clock = solve_clock_for_target(
        &spec.clock,
        spec.clock.default_hse_mhz,
        spec.clock.max_sysclk_mhz,
    );
    ChipConfig {
        board_id: spec.board_id.clone(),
        mcu: spec.mcu.clone(),
        clock,
        pins,
    }
}

/// Save a [`ChipConfig`] to `<project_dir>/ravom-pins.json`.
pub fn save_chip_config(project_dir: &Path, cfg: &ChipConfig) -> Result<PathBuf> {
    let path = project_dir.join("ravom-pins.json");
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(&path, json)?;
    Ok(path)
}

/// Load `<project_dir>/ravom-pins.json` when present.
pub fn load_chip_config(project_dir: &Path) -> Option<ChipConfig> {
    let text = fs::read_to_string(project_dir.join("ravom-pins.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Generate a clean `no_std` Rust `src/board_init.rs` matching `cfg` and `spec`.
pub fn generate_board_init_rs(spec: &ChipPinoutSpec, cfg: &ChipConfig) -> String {
    let report = evaluate_clock(&spec.clock, &cfg.clock);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! Auto-generated by Ravomi Pinout & Clock Tree Configurator."
    );
    let _ = writeln!(
        out,
        "//! Target: {} ({}, {}) — edit `ravom-pins.toml` or regenerate in Ravomi.\n",
        spec.mcu, spec.core, spec.package
    );
    let _ = writeln!(out, "#![allow(dead_code)]\n");
    let _ = writeln!(
        out,
        "/// Configured clock tree frequencies (Hz) — topology: {}.",
        spec.clock.topology.label()
    );
    match spec.clock.topology {
        ClockTopology::Stm32Arm => {
            let _ = writeln!(
                out,
                "pub const SYSCLK_HZ: u32 = {}_000_000;",
                report.sysclk_mhz
            );
            let _ = writeln!(out, "pub const HCLK_HZ: u32 = {}_000_000;", report.hclk_mhz);
            let _ = writeln!(out, "pub const APB1_HZ: u32 = {}_000_000;", report.apb1_mhz);
            let _ = writeln!(out, "pub const APB2_HZ: u32 = {}_000_000;", report.apb2_mhz);
            let _ = writeln!(
                out,
                "/// Clock source: {} (HSE={} MHz, PLL M={}, N={}, P={}, AHB/{}, APB1/{}, APB2/{}).",
                cfg.clock.source.label(),
                cfg.clock.hse_mhz,
                cfg.clock.pll_m,
                cfg.clock.pll_n,
                cfg.clock.pll_p,
                cfg.clock.ahb_div,
                cfg.clock.apb1_div,
                cfg.clock.apb2_div,
            );
        }
        ClockTopology::Esp32 => {
            let _ = writeln!(
                out,
                "pub const CPU_CLK_HZ: u32 = {}_000_000;",
                report.sysclk_mhz
            );
            let _ = writeln!(
                out,
                "pub const APB_CLK_HZ: u32 = {}_000_000;",
                report.apb1_mhz
            );
            let _ = writeln!(out, "pub const USB_JTAG_HZ: u32 = 48_000_000;");
            let _ = writeln!(out, "pub const RTC_SLOW_HZ: u32 = 150_000;");
            let _ = writeln!(
                out,
                "/// Clock source: {} (XTAL={} MHz, BBPLL M={}, N={}, P={}, APB/{}).",
                cfg.clock.source.label(),
                cfg.clock.hse_mhz,
                cfg.clock.pll_m,
                cfg.clock.pll_n,
                cfg.clock.pll_p,
                cfg.clock.apb1_div,
            );
        }
        ClockTopology::Rp2xxx => {
            let _ = writeln!(
                out,
                "pub const CLK_SYS_HZ: u32 = {}_000_000;",
                report.sysclk_mhz
            );
            let _ = writeln!(
                out,
                "pub const CLK_PERI_HZ: u32 = {}_000_000;",
                report.hclk_mhz
            );
            let _ = writeln!(out, "pub const CLK_USB_HZ: u32 = 48_000_000;");
            let _ = writeln!(out, "pub const CLK_ADC_HZ: u32 = 48_000_000;");
            let _ = writeln!(out, "pub const CLK_RTC_HZ: u32 = 46_875;");
            let _ = writeln!(
                out,
                "/// Clock source: {} (XOSC={} MHz, PLL_SYS M={}, N={}, P={}).",
                cfg.clock.source.label(),
                cfg.clock.hse_mhz,
                cfg.clock.pll_m,
                cfg.clock.pll_n,
                cfg.clock.pll_p,
            );
        }
        ClockTopology::AvrMcs51 => {
            let adc_hz = (report.hclk_mhz.saturating_mul(1_000_000)) / 128;
            let _ = writeln!(
                out,
                "pub const CPU_CLK_HZ: u32 = {}_000_000;",
                report.hclk_mhz
            );
            let _ = writeln!(
                out,
                "pub const IO_CLK_HZ: u32 = {}_000_000;",
                report.hclk_mhz
            );
            let _ = writeln!(out, "pub const ADC_CLK_HZ: u32 = {adc_hz};");
            let _ = writeln!(
                out,
                "pub const TIMER_CLK_HZ: u32 = {}_000_000;",
                report.hclk_mhz
            );
            let _ = writeln!(
                out,
                "/// Clock source: {} (OSC={} MHz, CLKPR /{} — no PLL).",
                cfg.clock.source.label(),
                cfg.clock.hse_mhz,
                cfg.clock.ahb_div,
            );
        }
        ClockTopology::NordicHfLf => {
            let _ = writeln!(
                out,
                "pub const HFCLK_HZ: u32 = {}_000_000;",
                report.hclk_mhz
            );
            let _ = writeln!(out, "pub const RADIO_CLK_HZ: u32 = 64_000_000;");
            let _ = writeln!(out, "pub const LFCLK_HZ: u32 = 32_768;");
            let _ = writeln!(
                out,
                "/// Clock source: {} (HFXO={} MHz, LFCLK=32.768 kHz).",
                cfg.clock.source.label(),
                cfg.clock.hse_mhz,
            );
        }
    }
    let _ = writeln!(out, "// {}\n", spec.rcc_gpio_base_comment);

    let _ = writeln!(
        out,
        "/// Configured pin assignments from `ravom-pins.toml`."
    );
    let _ = writeln!(out, "pub const PIN_MAP: &[(&str, &str, &str)] = &[");
    for (pin, assign) in &cfg.pins {
        let _ = writeln!(
            out,
            "    (\"{pin}\", \"{}\", \"{}\"),",
            assign.function, assign.label
        );
    }
    let _ = writeln!(out, "];\n");

    let _ = writeln!(
        out,
        "/// Initialize board GPIO outputs configured in Ravomi Pinout."
    );
    let _ = writeln!(out, "pub fn init_board_pins() {{");
    if spec.board_id == "baudpico_stm32c532" {
        if let Some(assign) = cfg.pins.get("PE2") {
            if assign.function == "GPIO_Output" {
                let _ = writeln!(
                    out,
                    "    // STM32C532 RM0522: RCC_AHB2ENR @ 0x4402_0C8C, GPIOE_MODER @ 0x4202_1000"
                );
                let _ = writeln!(out, "    unsafe {{");
                let _ = writeln!(out, "        let rcc = 0x4402_0C8C as *mut u32;");
                let _ = writeln!(
                    out,
                    "        core::ptr::write_volatile(rcc, core::ptr::read_volatile(rcc) | (1 << 4));"
                );
                let _ = writeln!(out, "        let moder = 0x4202_1000 as *mut u32;");
                let _ = writeln!(out, "        let cur = core::ptr::read_volatile(moder);");
                let _ = writeln!(
                    out,
                    "        core::ptr::write_volatile(moder, (cur & !(0x3 << 4)) | (0x1 << 4));"
                );
                let _ = writeln!(out, "    }}");
            }
        }
    } else if let Some(assign) = cfg.pins.get("PC13") {
        if assign.function == "GPIO_Output" {
            let _ = writeln!(
                out,
                "    // STM32F103: RCC_APB2ENR @ 0x4002_1018, GPIOC_CRH @ 0x4001_1004"
            );
            let _ = writeln!(out, "    unsafe {{");
            let _ = writeln!(out, "        let rcc = 0x4002_1018 as *mut u32;");
            let _ = writeln!(
                out,
                "        core::ptr::write_volatile(rcc, core::ptr::read_volatile(rcc) | (1 << 4));"
            );
            let _ = writeln!(out, "        let crh = 0x4001_1004 as *mut u32;");
            let _ = writeln!(out, "        let cur = core::ptr::read_volatile(crh);");
            let _ = writeln!(
                out,
                "        core::ptr::write_volatile(crh, (cur & !(0xF << 20)) | (0x2 << 20));"
            );
            let _ = writeln!(out, "    }}");
        }
    }
    let _ = writeln!(out, "}}");
    out
}

/// Write both `ravom-pins.toml` and `src/board_init.rs` into `project_dir`.
pub fn generate_project_board_files(
    project_dir: &Path,
    spec: &ChipPinoutSpec,
    cfg: &ChipConfig,
) -> Result<(PathBuf, PathBuf)> {
    let toml_path = save_chip_config(project_dir, cfg)?;
    let src_dir = project_dir.join("src");
    fs::create_dir_all(&src_dir)?;
    let rs_path = src_dir.join("board_init.rs");
    fs::write(&rs_path, generate_board_init_rs(spec, cfg))?;
    Ok((toml_path, rs_path))
}

// ---------------------------------------------------------------------------
// Pin Helpers & Curated Built-in Chip Specs
// ---------------------------------------------------------------------------

fn gpio_pin(number: u16, name: &str, side: PinSide, funcs: &[&str]) -> PinDef {
    PinDef {
        number,
        name: name.to_string(),
        side,
        fixed_role: None,
        functions: funcs.iter().map(|s| (*s).to_string()).collect(),
    }
}

fn fixed_pin(number: u16, name: &str, side: PinSide, role: PinRole) -> PinDef {
    PinDef {
        number,
        name: name.to_string(),
        side,
        fixed_role: Some(role),
        functions: Vec::new(),
    }
}

const STD_GPIO: &[&str] = &["GPIO_Output", "GPIO_Input", "Analog"];
const DIG_GPIO: &[&str] = &["GPIO_Output", "GPIO_Input"];
const UART2_TX: &[&str] = &[
    "USART2_TX",
    "TIM2_CH3",
    "GPIO_Output",
    "GPIO_Input",
    "Analog",
];
const UART2_RX: &[&str] = &[
    "USART2_RX",
    "TIM2_CH4",
    "GPIO_Output",
    "GPIO_Input",
    "Analog",
];
const UART1_TX: &[&str] = &["USART1_TX", "TIM1_CH2", "GPIO_Output", "GPIO_Input"];
const UART1_RX: &[&str] = &["USART1_RX", "TIM1_CH3", "GPIO_Output", "GPIO_Input"];
const SPI1_SCK: &[&str] = &["SPI1_SCK", "GPIO_Output", "GPIO_Input", "Analog"];
const SPI1_MISO: &[&str] = &["SPI1_MISO", "GPIO_Output", "GPIO_Input", "Analog"];
const SPI1_MOSI: &[&str] = &["SPI1_MOSI", "GPIO_Output", "GPIO_Input", "Analog"];
const I2C1_SCL: &[&str] = &["I2C1_SCL", "TIM4_CH1", "GPIO_Output", "GPIO_Input"];
const I2C1_SDA: &[&str] = &["I2C1_SDA", "TIM4_CH2", "GPIO_Output", "GPIO_Input"];
const USB_DM: &[&str] = &["USB_DM", "CAN_RX", "GPIO_Output", "GPIO_Input"];
const USB_DP: &[&str] = &["USB_DP", "CAN_TX", "GPIO_Output", "GPIO_Input"];
const SWDIO_FN: &[&str] = &["SWDIO", "GPIO_Output", "GPIO_Input"];
const SWCLK_FN: &[&str] = &["SWCLK", "GPIO_Output", "GPIO_Input"];
const TIM1_CH1_FN: &[&str] = &["TIM1_CH1", "MCO", "GPIO_Output", "GPIO_Input"];

/// Official BaudPico STM32C532 (`STM32C532CCT6`, LQFP48) pinout & 144 MHz clock tree spec.
pub fn baudpico_stm32c532_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "baudpico_stm32c532".to_string(),
        mcu: "STM32C532CCT6".to_string(),
        core: "Cortex-M33".to_string(),
        package: "LQFP48".to_string(),
        rcc_gpio_base_comment:
            "STM32C532 RM0522: RCC @ 0x4402_0C00, GPIOA..E @ 0x4202_0000..0x4202_1000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 16,
            default_hse_mhz: 8,
            max_sysclk_mhz: 144,
            max_apb1_mhz: 144,
            max_apb2_mhz: 144,
            pll_m_range: (1, 8),
            pll_n_range: (8, 128),
            pll_p_options: vec![1, 2, 4],
        },
        pins: vec![
            // Left side: 1..12
            gpio_pin(1, "PE2", Left, STD_GPIO),
            gpio_pin(2, "PC13", Left, STD_GPIO),
            gpio_pin(3, "PC14", Left, STD_GPIO),
            gpio_pin(4, "PC15", Left, STD_GPIO),
            fixed_pin(5, "PH0-OSC_IN", Left, System),
            fixed_pin(6, "PH1-OSC_OUT", Left, System),
            fixed_pin(7, "NRST", Left, Reset),
            fixed_pin(8, "VREF-", Left, Power),
            fixed_pin(9, "VREF+", Left, Power),
            gpio_pin(10, "PA0", Left, STD_GPIO),
            gpio_pin(11, "PA1", Left, STD_GPIO),
            gpio_pin(12, "PA2", Left, UART2_TX),
            // Bottom side: 13..24
            gpio_pin(13, "PA3", Bottom, UART2_RX),
            gpio_pin(14, "PA4", Bottom, STD_GPIO),
            gpio_pin(15, "PA5", Bottom, SPI1_SCK),
            gpio_pin(16, "PA6", Bottom, SPI1_MISO),
            gpio_pin(17, "PA7", Bottom, SPI1_MOSI),
            gpio_pin(18, "PB0", Bottom, STD_GPIO),
            gpio_pin(19, "PB1", Bottom, STD_GPIO),
            gpio_pin(20, "PB2", Bottom, STD_GPIO),
            gpio_pin(21, "PB10", Bottom, STD_GPIO),
            fixed_pin(22, "VCAP", Bottom, Power),
            fixed_pin(23, "VSS_1", Bottom, Power),
            fixed_pin(24, "VDD_1", Bottom, Power),
            // Right side: 25..36
            gpio_pin(25, "PB12", Right, STD_GPIO),
            gpio_pin(26, "PB13", Right, STD_GPIO),
            gpio_pin(27, "PB14", Right, STD_GPIO),
            gpio_pin(28, "PB15", Right, STD_GPIO),
            gpio_pin(29, "PA8", Right, TIM1_CH1_FN),
            gpio_pin(30, "PA9", Right, UART1_TX),
            gpio_pin(31, "PA10", Right, UART1_RX),
            gpio_pin(32, "PA11", Right, USB_DM),
            gpio_pin(33, "PA12", Right, USB_DP),
            gpio_pin(34, "PA13", Right, SWDIO_FN),
            fixed_pin(35, "VSS_2", Right, Power),
            fixed_pin(36, "VDD_2", Right, Power),
            // Top side: 37..48
            gpio_pin(37, "PA14", Top, SWCLK_FN),
            gpio_pin(38, "PA15", Top, STD_GPIO),
            gpio_pin(39, "PB3", Top, STD_GPIO),
            gpio_pin(40, "PB4", Top, STD_GPIO),
            gpio_pin(41, "PB5", Top, STD_GPIO),
            gpio_pin(42, "PB6", Top, I2C1_SCL),
            gpio_pin(43, "PB7", Top, I2C1_SDA),
            fixed_pin(44, "BOOT0", Top, System),
            gpio_pin(45, "PB8", Top, I2C1_SCL),
            gpio_pin(46, "PB9", Top, I2C1_SDA),
            fixed_pin(47, "VSS_3", Top, Power),
            fixed_pin(48, "VDD_3", Top, Power),
        ],
    }
}

/// BluePill STM32F103C8T6 (LQFP48) pinout & 72 MHz clock tree spec.
pub fn bluepill_stm32f103c8_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "bluepill_f103c8".to_string(),
        mcu: "STM32F103C8T6".to_string(),
        core: "Cortex-M3".to_string(),
        package: "LQFP48".to_string(),
        rcc_gpio_base_comment:
            "STM32F103 RM0008: RCC @ 0x4002_1000, GPIOA..C @ 0x4001_0800..0x4001_1000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 8,
            default_hse_mhz: 8,
            max_sysclk_mhz: 72,
            max_apb1_mhz: 36,
            max_apb2_mhz: 72,
            pll_m_range: (1, 2),
            pll_n_range: (2, 16),
            pll_p_options: vec![1],
        },
        pins: vec![
            // Left side: 1..12
            fixed_pin(1, "VBAT", Left, Power),
            gpio_pin(2, "PC13", Left, STD_GPIO),
            gpio_pin(3, "PC14", Left, STD_GPIO),
            gpio_pin(4, "PC15", Left, STD_GPIO),
            fixed_pin(5, "PD0-OSC_IN", Left, System),
            fixed_pin(6, "PD1-OSC_OUT", Left, System),
            fixed_pin(7, "NRST", Left, Reset),
            fixed_pin(8, "VSSA", Left, Power),
            fixed_pin(9, "VDDA", Left, Power),
            gpio_pin(10, "PA0", Left, STD_GPIO),
            gpio_pin(11, "PA1", Left, STD_GPIO),
            gpio_pin(12, "PA2", Left, UART2_TX),
            // Bottom side: 13..24
            gpio_pin(13, "PA3", Bottom, UART2_RX),
            gpio_pin(14, "PA4", Bottom, STD_GPIO),
            gpio_pin(15, "PA5", Bottom, SPI1_SCK),
            gpio_pin(16, "PA6", Bottom, SPI1_MISO),
            gpio_pin(17, "PA7", Bottom, SPI1_MOSI),
            gpio_pin(18, "PB0", Bottom, STD_GPIO),
            gpio_pin(19, "PB1", Bottom, STD_GPIO),
            gpio_pin(20, "PB2", Bottom, STD_GPIO),
            gpio_pin(21, "PB10", Bottom, STD_GPIO),
            gpio_pin(22, "PB11", Bottom, STD_GPIO),
            fixed_pin(23, "VSS_1", Bottom, Power),
            fixed_pin(24, "VDD_1", Bottom, Power),
            // Right side: 25..36
            gpio_pin(25, "PB12", Right, STD_GPIO),
            gpio_pin(26, "PB13", Right, STD_GPIO),
            gpio_pin(27, "PB14", Right, STD_GPIO),
            gpio_pin(28, "PB15", Right, STD_GPIO),
            gpio_pin(29, "PA8", Right, TIM1_CH1_FN),
            gpio_pin(30, "PA9", Right, UART1_TX),
            gpio_pin(31, "PA10", Right, UART1_RX),
            gpio_pin(32, "PA11", Right, USB_DM),
            gpio_pin(33, "PA12", Right, USB_DP),
            gpio_pin(34, "PA13", Right, SWDIO_FN),
            fixed_pin(35, "VSS_2", Right, Power),
            fixed_pin(36, "VDD_2", Right, Power),
            // Top side: 37..48
            gpio_pin(37, "PA14", Top, SWCLK_FN),
            gpio_pin(38, "PA15", Top, STD_GPIO),
            gpio_pin(39, "PB3", Top, STD_GPIO),
            gpio_pin(40, "PB4", Top, STD_GPIO),
            gpio_pin(41, "PB5", Top, STD_GPIO),
            gpio_pin(42, "PB6", Top, I2C1_SCL),
            gpio_pin(43, "PB7", Top, I2C1_SDA),
            fixed_pin(44, "BOOT0", Top, System),
            gpio_pin(45, "PB8", Top, I2C1_SCL),
            gpio_pin(46, "PB9", Top, I2C1_SDA),
            fixed_pin(47, "VSS_3", Top, Power),
            fixed_pin(48, "VDD_3", Top, Power),
        ],
    }
}

/// Espressif ESP32-C3 (QFN32) pinout & 160 MHz RISC-V clock tree spec.
pub fn esp32_c3_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "esp32-c3-devkitm-1".to_string(),
        mcu: "ESP32-C3".to_string(),
        core: "RISC-V 32-bit".to_string(),
        package: "QFN32".to_string(),
        rcc_gpio_base_comment: "ESP32-C3 TRM: GPIO @ 0x6000_4000, SYSTEM @ 0x600C_0000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 20,
            default_hse_mhz: 40,
            max_sysclk_mhz: 160,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (4, 16),
            pll_p_options: vec![1, 2, 4],
        },
        pins: vec![
            // Left: 1..8
            fixed_pin(1, "LNA_IN", Left, System),
            fixed_pin(2, "VDD3P3_1", Left, Power),
            fixed_pin(3, "VDD3P3_2", Left, Power),
            gpio_pin(
                4,
                "GPIO0",
                Left,
                &[
                    "ADC1_CH0",
                    "XTAL_32K_P",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                5,
                "GPIO1",
                Left,
                &[
                    "ADC1_CH1",
                    "XTAL_32K_N",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                6,
                "GPIO2",
                Left,
                &["ADC1_CH2", "FSPIQ", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(7, "CHIP_EN", Left, Reset),
            gpio_pin(
                8,
                "GPIO3",
                Left,
                &["ADC1_CH3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            // Bottom: 9..16
            gpio_pin(
                9,
                "GPIO4",
                Bottom,
                &[
                    "MTMS",
                    "ADC1_CH4",
                    "FSPIHD",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                10,
                "GPIO5",
                Bottom,
                &[
                    "MTDI",
                    "ADC2_CH0",
                    "FSPIWP",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            fixed_pin(11, "VDD3P3_RTC", Bottom, Power),
            gpio_pin(
                12,
                "GPIO6",
                Bottom,
                &["MTCK", "FSPICLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                13,
                "GPIO7",
                Bottom,
                &["MTDO", "FSPID", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                14,
                "GPIO8",
                Bottom,
                &["I2C0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                15,
                "GPIO9",
                Bottom,
                &["BOOT", "I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                16,
                "GPIO10",
                Bottom,
                &["FSPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 17..24
            fixed_pin(17, "VDD3P3_CPU", Right, Power),
            fixed_pin(18, "VDD_SPI", Right, Power),
            gpio_pin(19, "GPIO12", Right, &["SPIHD", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(20, "GPIO13", Right, &["SPIWP", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                21,
                "GPIO14",
                Right,
                &["SPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                22,
                "GPIO15",
                Right,
                &["SPICLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(23, "GPIO16", Right, &["SPID", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(24, "GPIO17", Right, &["SPIQ", "GPIO_Output", "GPIO_Input"]),
            // Top: 25..32
            gpio_pin(25, "GPIO18", Top, &["USB_D-", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(26, "GPIO19", Top, &["USB_D+", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                27,
                "GPIO20",
                Top,
                &["UART0_RX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                28,
                "GPIO21",
                Top,
                &["UART0_TX", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(29, "XTAL_N", Top, System),
            fixed_pin(30, "XTAL_P", Top, System),
            fixed_pin(31, "VDDA_1", Top, Power),
            fixed_pin(32, "VDDA_2", Top, Power),
        ],
    }
}

/// Espressif ESP32-S3 (QFN56) pinout & 240 MHz Xtensa LX7 Dual-Core clock tree spec.
pub fn esp32_s3_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "esp32-s3-devkitc-1".to_string(),
        mcu: "ESP32-S3".to_string(),
        core: "Xtensa LX7 Dual-Core".to_string(),
        package: "QFN56".to_string(),
        rcc_gpio_base_comment: "ESP32-S3 TRM: GPIO @ 0x6000_4000, SYSTEM @ 0x600C_0000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 20,
            default_hse_mhz: 40,
            max_sysclk_mhz: 240,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (4, 24),
            pll_p_options: vec![1, 2, 4],
        },
        pins: vec![
            // Left: 1..14
            fixed_pin(1, "LNA_IN", Left, System),
            fixed_pin(2, "VDD3P3_1", Left, Power),
            fixed_pin(3, "VDD3P3_2", Left, Power),
            fixed_pin(4, "CHIP_PU", Left, Reset),
            gpio_pin(5, "GPIO0", Left, &["BOOT", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                6,
                "GPIO1",
                Left,
                &["ADC1_CH0", "TOUCH1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                7,
                "GPIO2",
                Left,
                &["ADC1_CH1", "TOUCH2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                8,
                "GPIO3",
                Left,
                &["ADC1_CH2", "TOUCH3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                9,
                "GPIO4",
                Left,
                &["ADC1_CH3", "TOUCH4", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                10,
                "GPIO5",
                Left,
                &["ADC1_CH4", "TOUCH5", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                11,
                "GPIO6",
                Left,
                &["ADC1_CH5", "TOUCH6", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                12,
                "GPIO7",
                Left,
                &["ADC1_CH6", "TOUCH7", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                13,
                "GPIO8",
                Left,
                &[
                    "I2C0_SDA",
                    "ADC1_CH7",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                14,
                "GPIO9",
                Left,
                &[
                    "I2C0_SCL",
                    "ADC1_CH8",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            // Bottom: 15..28
            gpio_pin(
                15,
                "GPIO10",
                Bottom,
                &["FSPICS0", "ADC1_CH9", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                16,
                "GPIO11",
                Bottom,
                &["FSPID", "ADC2_CH0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                17,
                "GPIO12",
                Bottom,
                &["FSPICLK", "ADC2_CH1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                18,
                "GPIO13",
                Bottom,
                &["FSPIQ", "ADC2_CH2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                19,
                "GPIO14",
                Bottom,
                &["FSPIWP", "ADC2_CH3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(20, "VDD3P3_RTC", Bottom, Power),
            gpio_pin(
                21,
                "GPIO15",
                Bottom,
                &[
                    "XTAL_32K_P",
                    "ADC2_CH4",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                22,
                "GPIO16",
                Bottom,
                &[
                    "XTAL_32K_N",
                    "ADC2_CH5",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                23,
                "GPIO17",
                Bottom,
                &[
                    "UART1_TX",
                    "ADC2_CH6",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                24,
                "GPIO18",
                Bottom,
                &[
                    "UART1_RX",
                    "ADC2_CH7",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                25,
                "GPIO19",
                Bottom,
                &["USB_D-", "ADC2_CH8", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                26,
                "GPIO20",
                Bottom,
                &["USB_D+", "ADC2_CH9", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(27, "GPIO21", Bottom, DIG_GPIO),
            gpio_pin(
                28,
                "GPIO26",
                Bottom,
                &["SPICS1", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 29..42
            fixed_pin(29, "VDD_SPI", Right, Power),
            gpio_pin(30, "GPIO27", Right, &["SPIHD", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(31, "GPIO28", Right, &["SPIWP", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                32,
                "GPIO29",
                Right,
                &["SPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                33,
                "GPIO30",
                Right,
                &["SPICLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(34, "GPIO31", Right, &["SPIQ", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(35, "GPIO32", Right, &["SPID", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                36,
                "GPIO33",
                Right,
                &["FSPIHD", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                37,
                "GPIO34",
                Right,
                &["FSPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(38, "GPIO35", Right, &["FSPID", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                39,
                "GPIO36",
                Right,
                &["FSPICLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(40, "GPIO37", Right, &["FSPIQ", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                41,
                "GPIO38",
                Right,
                &["FSPIWP", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(42, "GPIO39", Right, &["MTCK", "GPIO_Output", "GPIO_Input"]),
            // Top: 43..56
            gpio_pin(43, "GPIO40", Top, &["MTDO", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(44, "VDD3P3_CPU", Top, Power),
            gpio_pin(45, "GPIO41", Top, &["MTDI", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(46, "GPIO42", Top, &["MTMS", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                47,
                "GPIO44",
                Top,
                &["UART0_RX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                48,
                "GPIO43",
                Top,
                &["UART0_TX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(49, "GPIO45", Top, DIG_GPIO),
            gpio_pin(50, "GPIO46", Top, DIG_GPIO),
            fixed_pin(51, "XTAL_N", Top, System),
            fixed_pin(52, "XTAL_P", Top, System),
            fixed_pin(53, "VDDA_1", Top, Power),
            fixed_pin(54, "VDDA_2", Top, Power),
            gpio_pin(55, "GPIO47", Top, DIG_GPIO),
            gpio_pin(56, "GPIO48", Top, &["RGB_LED", "GPIO_Output", "GPIO_Input"]),
        ],
    }
}

/// Raspberry Pi RP2040 (QFN56) pinout & 133 MHz Cortex-M0+ Dual-Core clock tree spec.
pub fn rp2040_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "pico".to_string(),
        mcu: "RP2040".to_string(),
        core: "Cortex-M0+ Dual-Core".to_string(),
        package: "QFN56".to_string(),
        rcc_gpio_base_comment: "RP2040 Datasheet: IO_BANK0 @ 0x4001_4000, CLOCKS @ 0x4000_8000"
            .to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Rp2xxx,
            hsi_mhz: 6,
            default_hse_mhz: 12,
            max_sysclk_mhz: 133,
            max_apb1_mhz: 133,
            max_apb2_mhz: 133,
            pll_m_range: (1, 6),
            pll_n_range: (16, 160),
            pll_p_options: vec![1, 2, 4, 6, 12],
        },
        pins: vec![
            // Left: 1..14
            fixed_pin(1, "IOVDD_1", Left, Power),
            gpio_pin(
                2,
                "GPIO0",
                Left,
                &[
                    "UART0_TX",
                    "I2C0_SDA",
                    "SPI0_RX",
                    "PWM0_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                3,
                "GPIO1",
                Left,
                &[
                    "UART0_RX",
                    "I2C0_SCL",
                    "SPI0_CSN",
                    "PWM0_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                4,
                "GPIO2",
                Left,
                &[
                    "SPI0_SCK",
                    "I2C1_SDA",
                    "PWM1_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                5,
                "GPIO3",
                Left,
                &["SPI0_TX", "I2C1_SCL", "PWM1_B", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                6,
                "GPIO4",
                Left,
                &[
                    "UART1_TX",
                    "SPI0_RX",
                    "I2C0_SDA",
                    "PWM2_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                7,
                "GPIO5",
                Left,
                &[
                    "UART1_RX",
                    "SPI0_CSN",
                    "I2C0_SCL",
                    "PWM2_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                8,
                "GPIO6",
                Left,
                &[
                    "SPI0_SCK",
                    "I2C1_SDA",
                    "PWM3_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                9,
                "GPIO7",
                Left,
                &["SPI0_TX", "I2C1_SCL", "PWM3_B", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(10, "IOVDD_2", Left, Power),
            gpio_pin(
                11,
                "GPIO8",
                Left,
                &[
                    "UART1_TX",
                    "SPI1_RX",
                    "I2C0_SDA",
                    "PWM4_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                12,
                "GPIO9",
                Left,
                &[
                    "UART1_RX",
                    "SPI1_CSN",
                    "I2C0_SCL",
                    "PWM4_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                13,
                "GPIO10",
                Left,
                &[
                    "SPI1_SCK",
                    "I2C1_SDA",
                    "PWM5_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                14,
                "GPIO11",
                Left,
                &["SPI1_TX", "I2C1_SCL", "PWM5_B", "GPIO_Output", "GPIO_Input"],
            ),
            // Bottom: 15..28
            gpio_pin(
                15,
                "GPIO12",
                Bottom,
                &[
                    "UART0_TX",
                    "SPI1_RX",
                    "I2C0_SDA",
                    "PWM6_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                16,
                "GPIO13",
                Bottom,
                &[
                    "UART0_RX",
                    "SPI1_CSN",
                    "I2C0_SCL",
                    "PWM6_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                17,
                "GPIO14",
                Bottom,
                &[
                    "SPI1_SCK",
                    "I2C1_SDA",
                    "PWM7_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                18,
                "GPIO15",
                Bottom,
                &["SPI1_TX", "I2C1_SCL", "PWM7_B", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(19, "TESTEN", Bottom, System),
            fixed_pin(20, "XIN", Bottom, System),
            fixed_pin(21, "XOUT", Bottom, System),
            fixed_pin(22, "IOVDD_3", Bottom, Power),
            fixed_pin(23, "DVDD_1", Bottom, Power),
            fixed_pin(24, "SWCLK", Bottom, System),
            fixed_pin(25, "SWDIO", Bottom, System),
            fixed_pin(26, "RUN", Bottom, Reset),
            gpio_pin(
                27,
                "GPIO16",
                Bottom,
                &[
                    "UART0_TX",
                    "SPI0_RX",
                    "I2C0_SDA",
                    "PWM0_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                28,
                "GPIO17",
                Bottom,
                &[
                    "UART0_RX",
                    "SPI0_CSN",
                    "I2C0_SCL",
                    "PWM0_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            // Right: 29..42
            gpio_pin(
                29,
                "GPIO18",
                Right,
                &[
                    "SPI0_SCK",
                    "I2C1_SDA",
                    "PWM1_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                30,
                "GPIO19",
                Right,
                &["SPI0_TX", "I2C1_SCL", "PWM1_B", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                31,
                "GPIO20",
                Right,
                &[
                    "UART1_TX",
                    "I2C0_SDA",
                    "PWM2_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                32,
                "GPIO21",
                Right,
                &[
                    "UART1_RX",
                    "I2C0_SCL",
                    "PWM2_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            fixed_pin(33, "IOVDD_4", Right, Power),
            gpio_pin(
                34,
                "GPIO22",
                Right,
                &["I2C1_SDA", "PWM3_A", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                35,
                "GPIO23",
                Right,
                &["I2C1_SCL", "PWM3_B", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                36,
                "GPIO24",
                Right,
                &[
                    "UART1_TX",
                    "I2C0_SDA",
                    "PWM4_A",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                37,
                "GPIO25",
                Right,
                &[
                    "UART1_RX",
                    "I2C0_SCL",
                    "PWM4_B",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                38,
                "GPIO26",
                Right,
                &[
                    "ADC0",
                    "SPI1_SCK",
                    "I2C1_SDA",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                39,
                "GPIO27",
                Right,
                &[
                    "ADC1",
                    "SPI1_TX",
                    "I2C1_SCL",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                40,
                "GPIO28",
                Right,
                &[
                    "ADC2",
                    "UART0_TX",
                    "SPI1_RX",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                41,
                "GPIO29",
                Right,
                &[
                    "ADC3",
                    "UART0_RX",
                    "SPI1_CSN",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            fixed_pin(42, "IOVDD_5", Right, Power),
            // Top: 43..56
            fixed_pin(43, "ADC_AVDD", Top, Power),
            fixed_pin(44, "VREG_IN", Top, Power),
            fixed_pin(45, "VREG_VOUT", Top, Power),
            fixed_pin(46, "USB_DM", Top, System),
            fixed_pin(47, "USB_DP", Top, System),
            fixed_pin(48, "USB_VDD", Top, Power),
            fixed_pin(49, "IOVDD_6", Top, Power),
            fixed_pin(50, "DVDD_2", Top, Power),
            fixed_pin(51, "QSPI_SD3", Top, System),
            fixed_pin(52, "QSPI_SCLK", Top, System),
            fixed_pin(53, "QSPI_SD0", Top, System),
            fixed_pin(54, "QSPI_SD2", Top, System),
            fixed_pin(55, "QSPI_SD1", Top, System),
            fixed_pin(56, "QSPI_SS", Top, System),
        ],
    }
}

/// Espressif ESP32 (QFN48) pinout & 240 MHz Xtensa LX6 Dual-Core clock tree spec.
pub fn esp32_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "esp32dev".to_string(),
        mcu: "ESP32".to_string(),
        core: "Xtensa LX6 Dual-Core".to_string(),
        package: "QFN48".to_string(),
        rcc_gpio_base_comment: "ESP32 TRM: GPIO @ 0x3FF4_4000, DPORT @ 0x3FF0_0000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 20,
            default_hse_mhz: 40,
            max_sysclk_mhz: 240,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (4, 24),
            pll_p_options: vec![1, 2, 4],
        },
        pins: vec![
            // Left: 1..12
            fixed_pin(1, "VDDA_1", Left, Power),
            fixed_pin(2, "LNA_IN", Left, System),
            fixed_pin(3, "VDD3P3_1", Left, Power),
            fixed_pin(4, "VDD3P3_2", Left, Power),
            gpio_pin(
                5,
                "GPIO36",
                Left,
                &["SENSOR_VP", "ADC1_CH0", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                6,
                "GPIO37",
                Left,
                &["SENSOR_CAPP", "ADC1_CH1", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                7,
                "GPIO38",
                Left,
                &["SENSOR_CAPN", "ADC1_CH2", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                8,
                "GPIO39",
                Left,
                &["SENSOR_VN", "ADC1_CH3", "GPIO_Input", "Analog"],
            ),
            fixed_pin(9, "CHIP_PU", Left, Reset),
            gpio_pin(10, "GPIO34", Left, &["ADC1_CH6", "GPIO_Input", "Analog"]),
            gpio_pin(11, "GPIO35", Left, &["ADC1_CH7", "GPIO_Input", "Analog"]),
            gpio_pin(
                12,
                "GPIO32",
                Left,
                &[
                    "XTAL_32K_P",
                    "ADC1_CH4",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            // Bottom: 13..24
            gpio_pin(
                13,
                "GPIO33",
                Bottom,
                &[
                    "XTAL_32K_N",
                    "ADC1_CH5",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                14,
                "GPIO25",
                Bottom,
                &["DAC_1", "ADC2_CH8", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                15,
                "GPIO26",
                Bottom,
                &["DAC_2", "ADC2_CH9", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                16,
                "GPIO27",
                Bottom,
                &["ADC2_CH7", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                17,
                "GPIO14",
                Bottom,
                &["MTMS", "HSPI_CLK", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                18,
                "GPIO12",
                Bottom,
                &["MTDI", "HSPI_Q", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(19, "VDD3P3_RTC", Bottom, Power),
            gpio_pin(
                20,
                "GPIO13",
                Bottom,
                &["MTCK", "HSPI_D", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                21,
                "GPIO15",
                Bottom,
                &["MTDO", "HSPI_CS0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                22,
                "GPIO2",
                Bottom,
                &["HSPI_WP", "ADC2_CH2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                23,
                "GPIO0",
                Bottom,
                &["BOOT", "ADC2_CH1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                24,
                "GPIO4",
                Bottom,
                &["HSPI_HD", "ADC2_CH0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            // Right: 25..36
            gpio_pin(
                25,
                "GPIO16",
                Right,
                &["UART2_RX", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(26, "VDD_SDIO", Right, Power),
            gpio_pin(
                27,
                "GPIO17",
                Right,
                &["UART2_TX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                28,
                "GPIO9",
                Right,
                &["SD_DATA2", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                29,
                "GPIO10",
                Right,
                &["SD_DATA3", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                30,
                "GPIO11",
                Right,
                &["SD_CMD", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(31, "GPIO6", Right, &["SD_CLK", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                32,
                "GPIO7",
                Right,
                &["SD_DATA0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                33,
                "GPIO8",
                Right,
                &["SD_DATA1", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                34,
                "GPIO5",
                Right,
                &["VSPI_CS0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                35,
                "GPIO18",
                Right,
                &["VSPI_CLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                36,
                "GPIO23",
                Right,
                &["VSPI_D", "GPIO_Output", "GPIO_Input"],
            ),
            // Top: 37..48
            fixed_pin(37, "VDD3P3_CPU", Top, Power),
            gpio_pin(38, "GPIO19", Top, &["VSPI_Q", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                39,
                "GPIO22",
                Top,
                &["I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(40, "GPIO3", Top, &["UART0_RX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(41, "GPIO1", Top, &["UART0_TX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                42,
                "GPIO21",
                Top,
                &["I2C0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(43, "VDDA_2", Top, Power),
            fixed_pin(44, "XTAL_N", Top, System),
            fixed_pin(45, "XTAL_P", Top, System),
            fixed_pin(46, "VDDA_3", Top, Power),
            fixed_pin(47, "CAP2", Top, System),
            fixed_pin(48, "CAP1", Top, System),
        ],
    }
}

/// Espressif ESP32-C6 (QFN32) pinout & 160 MHz RISC-V Wi-Fi 6 / Zigbee clock tree spec.
pub fn esp32_c6_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "esp32-c6-devkitc-1".to_string(),
        mcu: "ESP32-C6".to_string(),
        core: "RISC-V 32-bit".to_string(),
        package: "QFN32".to_string(),
        rcc_gpio_base_comment: "ESP32-C6 TRM: GPIO @ 0x6009_1000, PCR @ 0x6009_6000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 20,
            default_hse_mhz: 40,
            max_sysclk_mhz: 160,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 4),
            pll_n_range: (4, 16),
            pll_p_options: vec![1, 2, 4],
        },
        pins: vec![
            // Left: 1..8
            fixed_pin(1, "LNA_IN", Left, System),
            fixed_pin(2, "VDD3P3_1", Left, Power),
            fixed_pin(3, "VDD3P3_2", Left, Power),
            gpio_pin(
                4,
                "GPIO0",
                Left,
                &[
                    "XTAL_32K_P",
                    "ADC1_CH0",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                5,
                "GPIO1",
                Left,
                &[
                    "XTAL_32K_N",
                    "ADC1_CH1",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                6,
                "GPIO2",
                Left,
                &["ADC1_CH2", "FSPIQ", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(7, "CHIP_EN", Left, Reset),
            gpio_pin(
                8,
                "GPIO3",
                Left,
                &["ADC1_CH3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            // Bottom: 9..16
            gpio_pin(
                9,
                "GPIO4",
                Bottom,
                &[
                    "MTMS",
                    "ADC1_CH4",
                    "FSPIHD",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                10,
                "GPIO5",
                Bottom,
                &[
                    "MTDI",
                    "ADC1_CH5",
                    "FSPIWP",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                11,
                "GPIO6",
                Bottom,
                &[
                    "MTCK",
                    "ADC1_CH6",
                    "FSPICLK",
                    "GPIO_Output",
                    "GPIO_Input",
                    "Analog",
                ],
            ),
            gpio_pin(
                12,
                "GPIO7",
                Bottom,
                &["MTDO", "FSPID", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(13, "VDDPST1", Bottom, Power),
            gpio_pin(
                14,
                "GPIO8",
                Bottom,
                &["I2C0_SDA", "RGB_LED", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                15,
                "GPIO9",
                Bottom,
                &["BOOT", "I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                16,
                "GPIO12",
                Bottom,
                &["USB_D-", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 17..24
            gpio_pin(
                17,
                "GPIO13",
                Right,
                &["USB_D+", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                18,
                "GPIO15",
                Right,
                &["FSPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(19, "VDD_SPI", Right, Power),
            gpio_pin(
                20,
                "GPIO24",
                Right,
                &["SPICS0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(21, "GPIO25", Right, &["SPIQ", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(22, "GPIO26", Right, &["SPIWP", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(23, "GPIO28", Right, &["SPIHD", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                24,
                "GPIO29",
                Right,
                &["SPICLK", "GPIO_Output", "GPIO_Input"],
            ),
            // Top: 25..32
            gpio_pin(25, "GPIO30", Top, &["SPID", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                26,
                "GPIO16",
                Top,
                &["UART0_TX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                27,
                "GPIO17",
                Top,
                &["UART0_RX", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(28, "VDDPST2", Top, Power),
            fixed_pin(29, "XTAL_N", Top, System),
            fixed_pin(30, "XTAL_P", Top, System),
            fixed_pin(31, "VDDA_1", Top, Power),
            fixed_pin(32, "VDDA_2", Top, Power),
        ],
    }
}

/// Espressif ESP8266EX (QFN32) pinout & 160 MHz Xtensa L106 clock tree spec.
pub fn esp8266_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "nodemcuv2".to_string(),
        mcu: "ESP8266EX".to_string(),
        core: "Xtensa L106".to_string(),
        package: "QFN32".to_string(),
        rcc_gpio_base_comment: "ESP8266EX Datasheet: GPIO @ 0x6000_0300, IOMUX @ 0x6000_0800"
            .to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Esp32,
            hsi_mhz: 26,
            default_hse_mhz: 26,
            max_sysclk_mhz: 160,
            max_apb1_mhz: 80,
            max_apb2_mhz: 80,
            pll_m_range: (1, 2),
            pll_n_range: (4, 16),
            pll_p_options: vec![1, 2],
        },
        pins: vec![
            // Left: 1..8
            fixed_pin(1, "VDDA_1", Left, Power),
            fixed_pin(2, "LNA", Left, System),
            fixed_pin(3, "VDD3P3_1", Left, Power),
            fixed_pin(4, "VDD3P3_2", Left, Power),
            fixed_pin(5, "VDD_RTC", Left, Power),
            gpio_pin(6, "TOUT", Left, &["ADC0", "Analog"]),
            fixed_pin(7, "CHIP_EN", Left, Reset),
            gpio_pin(
                8,
                "GPIO16",
                Left,
                &["XPD_DCDC", "WAKE", "GPIO_Output", "GPIO_Input"],
            ),
            // Bottom: 9..16
            gpio_pin(
                9,
                "GPIO14",
                Bottom,
                &["MTMS", "HSPI_CLK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                10,
                "GPIO12",
                Bottom,
                &["MTDI", "HSPI_Q", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(11, "VDDPST_1", Bottom, Power),
            gpio_pin(
                12,
                "GPIO13",
                Bottom,
                &["MTCK", "HSPI_D", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                13,
                "GPIO15",
                Bottom,
                &["MTDO", "HSPI_CS", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                14,
                "GPIO2",
                Bottom,
                &["UART1_TX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(15, "GPIO0", Bottom, &["BOOT", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                16,
                "GPIO4",
                Bottom,
                &["I2C0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 17..24
            fixed_pin(17, "VDDPST_2", Right, Power),
            gpio_pin(18, "GPIO9", Right, &["SD_D2", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(19, "GPIO10", Right, &["SD_D3", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                20,
                "GPIO11",
                Right,
                &["SD_CMD", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(21, "GPIO6", Right, &["SD_CLK", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(22, "GPIO7", Right, &["SD_D0", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(23, "GPIO8", Right, &["SD_D1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                24,
                "GPIO5",
                Right,
                &["I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            // Top: 25..32
            gpio_pin(25, "GPIO3", Top, &["UART0_RX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(26, "GPIO1", Top, &["UART0_TX", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(27, "XTAL_OUT", Top, System),
            fixed_pin(28, "XTAL_IN", Top, System),
            fixed_pin(29, "VDDD", Top, Power),
            fixed_pin(30, "VDDA_2", Top, Power),
            fixed_pin(31, "RES12K", Top, System),
            fixed_pin(32, "EXT_RSTB", Top, Reset),
        ],
    }
}

/// Raspberry Pi RP2350A (QFN60) pinout & 150 MHz Cortex-M33 / Hazard3 clock tree spec.
pub fn rp2350_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "rpipico2".to_string(),
        mcu: "RP2350A".to_string(),
        core: "Cortex-M33 / Hazard3".to_string(),
        package: "QFN60".to_string(),
        rcc_gpio_base_comment: "RP2350 Datasheet: IO_BANK0 @ 0x4002_8000, CLOCKS @ 0x4001_0000"
            .to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Rp2xxx,
            hsi_mhz: 6,
            default_hse_mhz: 12,
            max_sysclk_mhz: 150,
            max_apb1_mhz: 150,
            max_apb2_mhz: 150,
            pll_m_range: (1, 6),
            pll_n_range: (16, 160),
            pll_p_options: vec![1, 2, 4, 6, 12],
        },
        pins: vec![
            // Left: 1..15
            fixed_pin(1, "IOVDD_1", Left, Power),
            gpio_pin(
                2,
                "GPIO0",
                Left,
                &[
                    "UART0_TX",
                    "I2C0_SDA",
                    "SPI0_RX",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                3,
                "GPIO1",
                Left,
                &[
                    "UART0_RX",
                    "I2C0_SCL",
                    "SPI0_CSN",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                4,
                "GPIO2",
                Left,
                &["SPI0_SCK", "I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                5,
                "GPIO3",
                Left,
                &["SPI0_TX", "I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                6,
                "GPIO4",
                Left,
                &[
                    "UART1_TX",
                    "SPI0_RX",
                    "I2C0_SDA",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                7,
                "GPIO5",
                Left,
                &[
                    "UART1_RX",
                    "SPI0_CSN",
                    "I2C0_SCL",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                8,
                "GPIO6",
                Left,
                &["SPI0_SCK", "I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                9,
                "GPIO7",
                Left,
                &["SPI0_TX", "I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(10, "IOVDD_2", Left, Power),
            gpio_pin(
                11,
                "GPIO8",
                Left,
                &[
                    "UART1_TX",
                    "SPI1_RX",
                    "I2C0_SDA",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                12,
                "GPIO9",
                Left,
                &[
                    "UART1_RX",
                    "SPI1_CSN",
                    "I2C0_SCL",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                13,
                "GPIO10",
                Left,
                &["SPI1_SCK", "I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                14,
                "GPIO11",
                Left,
                &["SPI1_TX", "I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(15, "DVDD_1", Left, Power),
            // Bottom: 16..30
            gpio_pin(
                16,
                "GPIO12",
                Bottom,
                &[
                    "UART0_TX",
                    "SPI1_RX",
                    "I2C0_SDA",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                17,
                "GPIO13",
                Bottom,
                &[
                    "UART0_RX",
                    "SPI1_CSN",
                    "I2C0_SCL",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                18,
                "GPIO14",
                Bottom,
                &["SPI1_SCK", "I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                19,
                "GPIO15",
                Bottom,
                &["SPI1_TX", "I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(20, "IOVDD_3", Bottom, Power),
            fixed_pin(21, "XIN", Bottom, System),
            fixed_pin(22, "XOUT", Bottom, System),
            fixed_pin(23, "DVDD_2", Bottom, Power),
            fixed_pin(24, "SWCLK", Bottom, System),
            fixed_pin(25, "SWDIO", Bottom, System),
            fixed_pin(26, "RUN", Bottom, Reset),
            gpio_pin(
                27,
                "GPIO16",
                Bottom,
                &[
                    "UART0_TX",
                    "SPI0_RX",
                    "I2C0_SDA",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                28,
                "GPIO17",
                Bottom,
                &[
                    "UART0_RX",
                    "SPI0_CSN",
                    "I2C0_SCL",
                    "GPIO_Output",
                    "GPIO_Input",
                ],
            ),
            gpio_pin(
                29,
                "GPIO18",
                Bottom,
                &["SPI0_SCK", "I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                30,
                "GPIO19",
                Bottom,
                &["SPI0_TX", "I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 31..45
            gpio_pin(
                31,
                "GPIO20",
                Right,
                &["UART1_TX", "I2C0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                32,
                "GPIO21",
                Right,
                &["UART1_RX", "I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(33, "IOVDD_4", Right, Power),
            gpio_pin(
                34,
                "GPIO22",
                Right,
                &["I2C1_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                35,
                "GPIO23",
                Right,
                &["I2C1_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                36,
                "GPIO24",
                Right,
                &["UART1_TX", "I2C0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                37,
                "GPIO25",
                Right,
                &["UART1_RX", "I2C0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                38,
                "GPIO26",
                Right,
                &["ADC0", "SPI1_SCK", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                39,
                "GPIO27",
                Right,
                &["ADC1", "SPI1_TX", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                40,
                "GPIO28",
                Right,
                &["ADC2", "UART0_TX", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                41,
                "GPIO29",
                Right,
                &["ADC3", "UART0_RX", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(42, "IOVDD_5", Right, Power),
            fixed_pin(43, "ADC_AVDD", Right, Power),
            fixed_pin(44, "VREG_AVDD", Right, Power),
            fixed_pin(45, "VREG_VIN", Right, Power),
            // Top: 46..60
            fixed_pin(46, "VREG_LX", Top, Power),
            fixed_pin(47, "VREG_PGND", Top, Power),
            fixed_pin(48, "USB_DM", Top, System),
            fixed_pin(49, "USB_DP", Top, System),
            fixed_pin(50, "USB_OTP_VDD", Top, Power),
            fixed_pin(51, "IOVDD_6", Top, Power),
            fixed_pin(52, "DVDD_3", Top, Power),
            fixed_pin(53, "QSPI_IOVDD", Top, Power),
            fixed_pin(54, "QSPI_SD3", Top, System),
            fixed_pin(55, "QSPI_SCLK", Top, System),
            fixed_pin(56, "QSPI_SD0", Top, System),
            fixed_pin(57, "QSPI_SD2", Top, System),
            fixed_pin(58, "QSPI_SD1", Top, System),
            fixed_pin(59, "QSPI_SS", Top, System),
            fixed_pin(60, "DVDD_4", Top, Power),
        ],
    }
}

/// Microchip ATmega328P (TQFP32) pinout & 20 MHz AVR clock tree spec.
pub fn atmega328p_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "uno".to_string(),
        mcu: "ATMEGA328P".to_string(),
        core: "AVR 8-bit".to_string(),
        package: "TQFP32".to_string(),
        rcc_gpio_base_comment: "ATmega328P Datasheet: PORTB @ 0x25, PORTC @ 0x28, PORTD @ 0x2B"
            .to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::AvrMcs51,
            hsi_mhz: 8,
            default_hse_mhz: 16,
            max_sysclk_mhz: 20,
            max_apb1_mhz: 20,
            max_apb2_mhz: 20,
            pll_m_range: (1, 2),
            pll_n_range: (1, 4),
            pll_p_options: vec![1, 2],
        },
        pins: vec![
            // Left: 1..8
            gpio_pin(
                1,
                "PD3",
                Left,
                &["INT1", "OC2B", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(2, "PD4", Left, &["T0", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(3, "GND_1", Left, Power),
            fixed_pin(4, "VCC_1", Left, Power),
            fixed_pin(5, "GND_2", Left, Power),
            fixed_pin(6, "VCC_2", Left, Power),
            fixed_pin(7, "PB6-XTAL1", Left, System),
            fixed_pin(8, "PB7-XTAL2", Left, System),
            // Bottom: 9..16
            gpio_pin(
                9,
                "PD5",
                Bottom,
                &["OC0B", "T1", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                10,
                "PD6",
                Bottom,
                &["OC0A", "AIN0", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(11, "PD7", Bottom, &["AIN1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                12,
                "PB0",
                Bottom,
                &["ICP1", "CLKO", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(13, "PB1", Bottom, &["OC1A", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                14,
                "PB2",
                Bottom,
                &["SPI_SS", "OC1B", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                15,
                "PB3",
                Bottom,
                &["SPI_MOSI", "OC2A", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                16,
                "PB4",
                Bottom,
                &["SPI_MISO", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 17..24
            gpio_pin(17, "PB5", Right, &["SPI_SCK", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(18, "AVCC", Right, Power),
            gpio_pin(19, "ADC6", Right, &["ADC6", "Analog"]),
            fixed_pin(20, "AREF", Right, Power),
            fixed_pin(21, "GND_3", Right, Power),
            gpio_pin(22, "ADC7", Right, &["ADC7", "Analog"]),
            gpio_pin(
                23,
                "PC0",
                Right,
                &["ADC0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                24,
                "PC1",
                Right,
                &["ADC1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            // Top: 25..32
            gpio_pin(
                25,
                "PC2",
                Top,
                &["ADC2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                26,
                "PC3",
                Top,
                &["ADC3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                27,
                "PC4",
                Top,
                &["I2C0_SDA", "ADC4", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                28,
                "PC5",
                Top,
                &["I2C0_SCL", "ADC5", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(29, "PC6-RESET", Top, Reset),
            gpio_pin(30, "PD0", Top, &["UART0_RX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(31, "PD1", Top, &["UART0_TX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(32, "PD2", Top, &["INT0", "GPIO_Output", "GPIO_Input"]),
        ],
    }
}

/// WCH CH32V003F4U6 (QFN20) pinout & 48 MHz QingKe V2A RISC-V clock tree spec.
pub fn ch32v003_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "ch32v003f4p6_evt_r0".to_string(),
        mcu: "CH32V003F4U6".to_string(),
        core: "QingKe V2A RISC-V".to_string(),
        package: "QFN20".to_string(),
        rcc_gpio_base_comment:
            "CH32V003 RM: RCC @ 0x4002_1000, GPIOA/C/D @ 0x4001_0800..0x4001_1400".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::Stm32Arm,
            hsi_mhz: 24,
            default_hse_mhz: 24,
            max_sysclk_mhz: 48,
            max_apb1_mhz: 48,
            max_apb2_mhz: 48,
            pll_m_range: (1, 2),
            pll_n_range: (2, 4),
            pll_p_options: vec![1, 2],
        },
        pins: vec![
            // Left: 1..5
            gpio_pin(
                1,
                "PD4",
                Left,
                &["ADC7", "TIM2_CH1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                2,
                "PD5",
                Left,
                &["USART1_TX", "ADC5", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                3,
                "PD6",
                Left,
                &["USART1_RX", "ADC6", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(4, "PD7-NRST", Left, Reset),
            gpio_pin(
                5,
                "PA1",
                Left,
                &["OSC_IN", "ADC1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            // Bottom: 6..10
            gpio_pin(
                6,
                "PA2",
                Bottom,
                &["OSC_OUT", "ADC0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(7, "VSS", Bottom, Power),
            gpio_pin(
                8,
                "PD0",
                Bottom,
                &["TIM1_CH1N", "GPIO_Output", "GPIO_Input"],
            ),
            fixed_pin(9, "VDD", Bottom, Power),
            gpio_pin(
                10,
                "PC0",
                Bottom,
                &["TIM2_CH3", "GPIO_Output", "GPIO_Input"],
            ),
            // Right: 11..15
            gpio_pin(11, "PC1", Right, &["I2C1_SDA", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(12, "PC2", Right, &["I2C1_SCL", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(13, "PC3", Right, &["TIM1_CH3", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                14,
                "PC4",
                Right,
                &["ADC2", "TIM1_CH4", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(15, "PC5", Right, &["SPI1_SCK", "GPIO_Output", "GPIO_Input"]),
            // Top: 16..20
            gpio_pin(16, "PC6", Top, &["SPI1_MOSI", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(17, "PC7", Top, &["SPI1_MISO", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(18, "PD1-SWIO", Top, System),
            gpio_pin(
                19,
                "PD2",
                Top,
                &["ADC3", "TIM1_CH1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                20,
                "PD3",
                Top,
                &["ADC4", "TIM2_CH2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
        ],
    }
}

/// Nordic nRF52840 (QFN48) pinout & 64 MHz Cortex-M4F clock tree spec.
pub fn nrf52840_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "nrf52840_dk".to_string(),
        mcu: "NRF52840".to_string(),
        core: "Cortex-M4F".to_string(),
        package: "QFN48".to_string(),
        rcc_gpio_base_comment:
            "nRF52840 PS: P0 @ 0x5000_0000, P1 @ 0x5000_0300, CLOCK @ 0x4000_0000".to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::NordicHfLf,
            hsi_mhz: 64,
            default_hse_mhz: 32,
            max_sysclk_mhz: 64,
            max_apb1_mhz: 64,
            max_apb2_mhz: 64,
            pll_m_range: (1, 2),
            pll_n_range: (2, 4),
            pll_p_options: vec![1, 2],
        },
        pins: vec![
            // Left: 1..12
            fixed_pin(1, "DEC1", Left, Power),
            gpio_pin(2, "P0.00", Left, &["XL1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(3, "P0.01", Left, &["XL2", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                4,
                "P0.02",
                Left,
                &["AIN0", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                5,
                "P0.03",
                Left,
                &["AIN1", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                6,
                "P0.04",
                Left,
                &["AIN2", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                7,
                "P0.05",
                Left,
                &["AIN3", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(8, "P0.06", Left, &["UART0_TX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(9, "P0.07", Left, &["TRACECLK", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(
                10,
                "P0.08",
                Left,
                &["UART0_RX", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(11, "P0.09", Left, &["NFC1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(12, "P0.10", Left, &["NFC2", "GPIO_Output", "GPIO_Input"]),
            // Bottom: 13..24
            fixed_pin(13, "VDD_1", Bottom, Power),
            gpio_pin(
                14,
                "P0.11",
                Bottom,
                &["SPI0_SCK", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                15,
                "P0.12",
                Bottom,
                &["SPI0_MOSI", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                16,
                "P0.13",
                Bottom,
                &["SPI0_MISO", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(17, "P0.14", Bottom, DIG_GPIO),
            gpio_pin(18, "P0.15", Bottom, DIG_GPIO),
            gpio_pin(19, "P0.16", Bottom, DIG_GPIO),
            gpio_pin(20, "P0.17", Bottom, DIG_GPIO),
            fixed_pin(21, "P0.18-RESET", Bottom, Reset),
            gpio_pin(22, "P0.19", Bottom, DIG_GPIO),
            gpio_pin(23, "P0.20", Bottom, DIG_GPIO),
            fixed_pin(24, "DEC3", Bottom, Power),
            // Right: 25..36
            fixed_pin(25, "SWDCLK", Right, System),
            fixed_pin(26, "SWDIO", Right, System),
            gpio_pin(27, "P0.21", Right, DIG_GPIO),
            gpio_pin(28, "P0.22", Right, DIG_GPIO),
            gpio_pin(29, "P0.23", Right, DIG_GPIO),
            gpio_pin(30, "P0.24", Right, DIG_GPIO),
            gpio_pin(31, "P0.25", Right, DIG_GPIO),
            fixed_pin(32, "ANT", Right, System),
            fixed_pin(33, "VSS_PA", Right, Power),
            fixed_pin(34, "XC1", Right, System),
            fixed_pin(35, "XC2", Right, System),
            fixed_pin(36, "VDD_2", Right, Power),
            // Top: 37..48
            fixed_pin(37, "D-", Top, System),
            fixed_pin(38, "D+", Top, System),
            fixed_pin(39, "VBUS", Top, Power),
            fixed_pin(40, "VDDH", Top, Power),
            gpio_pin(
                41,
                "P0.26",
                Top,
                &["TWIM0_SDA", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                42,
                "P0.27",
                Top,
                &["TWIM0_SCL", "GPIO_Output", "GPIO_Input"],
            ),
            gpio_pin(
                43,
                "P0.28",
                Top,
                &["AIN4", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                44,
                "P0.29",
                Top,
                &["AIN5", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                45,
                "P0.30",
                Top,
                &["AIN6", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            gpio_pin(
                46,
                "P0.31",
                Top,
                &["AIN7", "GPIO_Output", "GPIO_Input", "Analog"],
            ),
            fixed_pin(47, "DEC4", Top, Power),
            fixed_pin(48, "VDD_3", Top, Power),
        ],
    }
}

/// Classic 8051 / STC89C52RC (LQFP44) pinout & 40 MHz clock tree spec.
pub fn mcs51_stc_spec() -> ChipPinoutSpec {
    use PinRole::{Power, Reset, System};
    use PinSide::{Bottom, Left, Right, Top};
    ChipPinoutSpec {
        board_id: "stc89c52rc".to_string(),
        mcu: "STC89C52RC".to_string(),
        core: "8051 8-bit".to_string(),
        package: "LQFP44".to_string(),
        rcc_gpio_base_comment: "8051 / STC89C52RC: P0 @ 0x80, P1 @ 0x90, P2 @ 0xA0, P3 @ 0xB0"
            .to_string(),
        provenance: PinoutProvenance::BuiltinExact,
        clock: ClockTreeSpec {
            topology: ClockTopology::AvrMcs51,
            hsi_mhz: 12,
            default_hse_mhz: 12,
            max_sysclk_mhz: 40,
            max_apb1_mhz: 40,
            max_apb2_mhz: 40,
            pll_m_range: (1, 3),
            pll_n_range: (1, 10),
            pll_p_options: vec![1, 2],
        },
        pins: vec![
            // Left: 1..11
            gpio_pin(1, "P1.5", Left, &["MOSI", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(2, "P1.6", Left, &["MISO", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(3, "P1.7", Left, &["SCK", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(4, "RST", Left, Reset),
            gpio_pin(5, "P3.0", Left, &["UART_RXD", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(6, "NC_1", Left, System),
            gpio_pin(7, "P3.1", Left, &["UART_TXD", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(8, "P3.2", Left, &["INT0", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(9, "P3.3", Left, &["INT1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(10, "P3.4", Left, &["T0", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(11, "P3.5", Left, &["T1", "GPIO_Output", "GPIO_Input"]),
            // Bottom: 12..22
            gpio_pin(12, "P3.6", Bottom, &["WR", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(13, "P3.7", Bottom, &["RD", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(14, "XTAL2", Bottom, System),
            fixed_pin(15, "XTAL1", Bottom, System),
            fixed_pin(16, "GND", Bottom, Power),
            fixed_pin(17, "NC_2", Bottom, System),
            gpio_pin(18, "P2.0", Bottom, &["A8", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(19, "P2.1", Bottom, &["A9", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(20, "P2.2", Bottom, &["A10", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(21, "P2.3", Bottom, &["A11", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(22, "P2.4", Bottom, &["A12", "GPIO_Output", "GPIO_Input"]),
            // Right: 23..33
            gpio_pin(23, "P2.5", Right, &["A13", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(24, "P2.6", Right, &["A14", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(25, "P2.7", Right, &["A15", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(26, "PSEN", Right, System),
            fixed_pin(27, "ALE", Right, System),
            fixed_pin(28, "NC_3", Right, System),
            fixed_pin(29, "EA", Right, System),
            gpio_pin(30, "P0.7", Right, &["AD7", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(31, "P0.6", Right, &["AD6", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(32, "P0.5", Right, &["AD5", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(33, "P0.4", Right, &["AD4", "GPIO_Output", "GPIO_Input"]),
            // Top: 34..44
            gpio_pin(34, "P0.3", Top, &["AD3", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(35, "P0.2", Top, &["AD2", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(36, "P0.1", Top, &["AD1", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(37, "P0.0", Top, &["AD0", "GPIO_Output", "GPIO_Input"]),
            fixed_pin(38, "VCC", Top, Power),
            fixed_pin(39, "NC_4", Top, System),
            gpio_pin(40, "P1.0", Top, &["T2", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(41, "P1.1", Top, &["T2EX", "GPIO_Output", "GPIO_Input"]),
            gpio_pin(42, "P1.2", Top, DIG_GPIO),
            gpio_pin(43, "P1.3", Top, DIG_GPIO),
            gpio_pin(44, "P1.4", Top, DIG_GPIO),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_quad_spec(spec: &ChipPinoutSpec, label: &str) {
        let total = spec.pins.len();
        assert!(total >= 16, "{label}: expected >= 16 pins, got {total}");
        assert_eq!(
            total % 4,
            0,
            "{label}: pin count {total} not divisible by 4"
        );
        assert!(total <= 64, "{label}: pin count {total} exceeds 64");

        let per_side = total / 4;
        let mut side_counts = [0usize; 4];
        let mut numbers = BTreeSet::new();
        let mut names = BTreeSet::new();
        for pin in &spec.pins {
            assert!(
                numbers.insert(pin.number),
                "{label}: duplicate pin number {}",
                pin.number
            );
            assert!(
                names.insert(pin.name.as_str()),
                "{label}: duplicate pin name {}",
                pin.name
            );
            match pin.side {
                PinSide::Left => side_counts[0] += 1,
                PinSide::Bottom => side_counts[1] += 1,
                PinSide::Right => side_counts[2] += 1,
                PinSide::Top => side_counts[3] += 1,
            }
        }
        assert_eq!(
            side_counts,
            [per_side, per_side, per_side, per_side],
            "{label}: asymmetric sides {side_counts:?}"
        );
        assert_eq!(
            numbers.iter().copied().collect::<Vec<_>>(),
            (1..=(total as u16)).collect::<Vec<_>>(),
            "{label}: pin numbers must be contiguous 1..={total}"
        );

        let solved = solve_clock_for_target(
            &spec.clock,
            spec.clock.default_hse_mhz,
            spec.clock.max_sysclk_mhz,
        );
        let report = evaluate_clock(&spec.clock, &solved);
        assert!(
            report.is_valid() && report.sysclk_mhz > 0,
            "{label}: invalid solved clock {:?} (warnings: {:?})",
            report,
            report.warnings
        );
    }

    #[test]
    fn solves_valid_clocks_for_stm32c532_and_stm32f103() {
        let c5 = baudpico_stm32c532_spec();
        let cfg_c5 = solve_clock_for_target(&c5.clock, 8, 144);
        let rep_c5 = evaluate_clock(&c5.clock, &cfg_c5);
        assert_eq!(rep_c5.sysclk_mhz, 144);
        assert!(rep_c5.is_valid(), "{:?}", rep_c5.warnings);

        let f1 = bluepill_stm32f103c8_spec();
        let cfg_f1 = solve_clock_for_target(&f1.clock, 8, 72);
        let rep_f1 = evaluate_clock(&f1.clock, &cfg_f1);
        assert_eq!(rep_f1.sysclk_mhz, 72);
        assert_eq!(rep_f1.apb1_mhz, 36);
        assert!(rep_f1.is_valid(), "{:?}", rep_f1.warnings);
    }

    #[test]
    fn flags_overclock_and_duplicate_pin_conflicts() {
        let f1 = bluepill_stm32f103c8_spec();
        let bad_clk = ClockConfig {
            source: ClockSource::PllHse,
            hse_mhz: 8,
            pll_m: 1,
            pll_n: 12,
            pll_p: 1,
            ahb_div: 1,
            apb1_div: 1,
            apb2_div: 1,
        };
        let rep = evaluate_clock(&f1.clock, &bad_clk);
        assert!(!rep.is_valid());
        assert!(rep.warnings.iter().any(|w| w.contains("SYSCLK")));
        assert!(rep.warnings.iter().any(|w| w.contains("APB1")));

        let mut cfg = default_chip_config(&f1);
        cfg.pins.insert(
            "PB6".to_string(),
            PinAssignment {
                function: "I2C1_SCL".to_string(),
                label: String::new(),
            },
        );
        cfg.pins.insert(
            "PB8".to_string(),
            PinAssignment {
                function: "I2C1_SCL".to_string(),
                label: String::new(),
            },
        );
        let conflicts = check_pin_conflicts(&cfg);
        assert!(conflicts.iter().any(|w| w.contains("I2C1_SCL")));
    }

    fn make_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ravomio_chip_cfg_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn generates_and_roundtrips_pinout_and_board_init() {
        let tmp = make_test_dir("roundtrip");
        let spec = baudpico_stm32c532_spec();
        let cfg = default_chip_config(&spec);
        let (cfg_path, rs_path) =
            generate_project_board_files(&tmp, &spec, &cfg).expect("generate");
        assert!(cfg_path.exists());
        assert!(rs_path.exists());
        let loaded = load_chip_config(&tmp).expect("reload chip config");
        assert_eq!(loaded, cfg);
        let code = fs::read_to_string(&rs_path).expect("read rs");
        assert!(code.contains("pub const SYSCLK_HZ: u32 = 144_000_000;"));
        assert!(code.contains("0x4402_0C8C"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn chip_pack_json_roundtrip_and_dir_discovery() {
        let tmp = make_test_dir("pack_dir");
        let mut original = esp32_c3_spec();
        original.provenance = PinoutProvenance::ExactPack;

        let saved_path = save_chip_pack_in_dir(&tmp, &original).expect("save pack");
        assert!(saved_path.exists());
        assert_eq!(
            saved_path.file_name().and_then(|n| n.to_str()),
            Some("esp32-c3.json")
        );

        let loaded = load_chip_pack_in_dir(&tmp, "ESP32-C3").expect("load by mcu");
        assert_eq!(loaded, original);
        assert_eq!(loaded.provenance, PinoutProvenance::ExactPack);

        let loaded_by_board =
            load_chip_pack_in_dir(&tmp, "esp32-c3-devkitm-1").expect("load by board_id");
        assert_eq!(loaded_by_board.mcu, "ESP32-C3");

        let all = list_chip_packs_in_dir(&tmp);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].mcu, "ESP32-C3");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn imports_stm32_data_json_lqfp48() {
        // Build a realistic 48-pin Embassy stm32-data-generated fixture.
        let mut pin_entries = Vec::new();
        let layout: [(u16, &[&str]); 48] = [
            (1, &["VBAT"]),
            (2, &["PC13"]),
            (3, &["PC14", "OSC32_IN"]),
            (4, &["PC15", "OSC32_OUT"]),
            (5, &["PD0", "OSC_IN"]),
            (6, &["PD1", "OSC_OUT"]),
            (7, &["NRST"]),
            (8, &["VSSA"]),
            (9, &["VDDA"]),
            (10, &["PA0"]),
            (11, &["PA1"]),
            (12, &["PA2"]),
            (13, &["PA3"]),
            (14, &["PA4"]),
            (15, &["PA5"]),
            (16, &["PA6"]),
            (17, &["PA7"]),
            (18, &["PB0"]),
            (19, &["PB1"]),
            (20, &["PB2"]),
            (21, &["PB10"]),
            (22, &["PB11"]),
            (23, &["VSS"]),
            (24, &["VDD"]),
            (25, &["PB12"]),
            (26, &["PB13"]),
            (27, &["PB14"]),
            (28, &["PB15"]),
            (29, &["PA8"]),
            (30, &["PA9"]),
            (31, &["PA10"]),
            (32, &["PA11"]),
            (33, &["PA12"]),
            (34, &["PA13"]),
            (35, &["VSS"]),
            (36, &["VDD"]),
            (37, &["PA14"]),
            (38, &["PA15"]),
            (39, &["PB3"]),
            (40, &["PB4"]),
            (41, &["PB5"]),
            (42, &["PB6"]),
            (43, &["PB7"]),
            (44, &["BOOT0"]),
            (45, &["PB8"]),
            (46, &["PB9"]),
            (47, &["VSS"]),
            (48, &["VDD"]),
        ];
        for (pos, sigs) in layout {
            pin_entries.push(serde_json::json!({
                "position": pos.to_string(),
                "signals": sigs,
            }));
        }
        let fixture = serde_json::json!({
            "name": "STM32G431CB",
            "family": "STM32G4",
            "packages": [
                {
                    "name": "STM32G431CBTx",
                    "package": "LQFP48",
                    "pins": pin_entries
                }
            ],
            "cores": [
                {
                    "name": "cm4",
                    "peripherals": [
                        { "name": "RCC", "address": 1073876992u64, "pins": [] },
                        {
                            "name": "USART1",
                            "pins": [
                                { "pin": "PA9", "signal": "TX" },
                                { "pin": "PA10", "signal": "RX" }
                            ]
                        },
                        {
                            "name": "SPI1",
                            "pins": [
                                { "pin": "PA5", "signal": "SCK" },
                                { "pin": "PA6", "signal": "MISO" },
                                { "pin": "PA7", "signal": "MOSI" }
                            ]
                        }
                    ]
                }
            ]
        });

        let json_str = serde_json::to_string(&fixture).expect("serialize fixture");
        let spec = import_stm32_data_json(&json_str, Some("LQFP48")).expect("import stm32-data");
        assert_eq!(spec.mcu, "STM32G431CB");
        assert_eq!(spec.core, "Cortex-M4");
        assert_eq!(spec.package, "LQFP48");
        assert_eq!(spec.provenance, PinoutProvenance::ExactPack);
        assert_eq!(spec.clock.max_sysclk_mhz, 170);
        assert!(spec.rcc_gpio_base_comment.contains("0x40021000"));
        assert_valid_quad_spec(&spec, "imported STM32G431CB");

        let pa9 = spec.pins.iter().find(|p| p.name == "PA9").expect("PA9");
        assert_eq!(pa9.side, PinSide::Right);
        assert!(pa9.functions.iter().any(|f| f == "USART1_TX"));

        let nrst = spec.pins.iter().find(|p| p.name == "NRST").expect("NRST");
        assert_eq!(nrst.fixed_role, Some(PinRole::Reset));

        let err = import_stm32_data_json(&json_str, Some("BGA176"));
        assert!(err.is_err());
    }

    #[test]
    fn try_chip_spec_for_board_matches_multi_vendor_and_returns_none_for_unknown() {
        let cases = [
            ("baudpico_stm32c532", None, "STM32C532CCT6", "LQFP48"),
            (
                "ststm32/bluepill_f103c8",
                Some("STM32F103C8T6"),
                "STM32F103C8T6",
                "LQFP48",
            ),
            ("esp32-c3-devkitm-1", Some("ESP32C3"), "ESP32-C3", "QFN32"),
            ("esp32-s3-devkitc-1", Some("ESP32S3"), "ESP32-S3", "QFN56"),
            ("esp32dev", Some("ESP32"), "ESP32", "QFN48"),
            ("esp32-c6-devkitc-1", Some("ESP32C6"), "ESP32-C6", "QFN32"),
            ("nodemcuv2", Some("ESP8266"), "ESP8266EX", "QFN32"),
            ("pico", Some("RP2040"), "RP2040", "QFN56"),
            ("rpipico2", Some("RP2350"), "RP2350A", "QFN60"),
            ("uno", Some("ATMEGA328P"), "ATMEGA328P", "TQFP32"),
            (
                "ch32v003f4p6_evt_r0",
                Some("CH32V003F4P6"),
                "CH32V003F4U6",
                "QFN20",
            ),
            ("nrf52840_dk", Some("NRF52840"), "NRF52840", "QFN48"),
            ("stc89c52rc", Some("STC89C52RC"), "STC89C52RC", "LQFP44"),
        ];
        for (board_id, mcu, expected_mcu, expected_pkg) in cases {
            let spec = try_chip_spec_for_board(board_id, mcu)
                .unwrap_or_else(|| panic!("expected match for {board_id} / {mcu:?}"));
            assert_eq!(spec.mcu, expected_mcu);
            assert_eq!(spec.package, expected_pkg);
            assert_eq!(spec.provenance, PinoutProvenance::BuiltinExact);
        }

        assert!(try_chip_spec_for_board("mystery_board_x", Some("UNKNOWN_MCU_9999")).is_none());
    }

    #[test]
    fn all_builtin_specs_have_valid_geometry_and_clocks() {
        let specs = builtin_chip_specs();
        assert_eq!(specs.len(), 13);
        for spec in &specs {
            assert_valid_quad_spec(spec, &spec.mcu);
            let cfg = default_chip_config(spec);
            for pin_name in cfg.pins.keys() {
                assert!(
                    spec.pins
                        .iter()
                        .any(|p| &p.name == pin_name && p.fixed_role.is_none()),
                    "{}: default config assigned unknown/fixed pin {pin_name}",
                    spec.mcu
                );
            }
        }
    }

    #[test]
    fn resolves_builtin_and_synthesized_mcu_descriptors() {
        let exact = resolve_chip_spec("STM32F103C8T6", Some("stm32f1"));
        assert_eq!(exact.provenance, PinoutProvenance::BuiltinExact);
        assert_valid_quad_spec(&exact, "STM32F103C8T6");
        assert!(find_pins_for_signal(&exact, "TIM1_CH1").contains(&"PA8".to_string()));

        let synthesized = resolve_chip_spec("GD32F103C8T6", Some("gd32f1"));
        assert_eq!(synthesized.provenance, PinoutProvenance::FamilyProfile);
        assert_valid_quad_spec(&synthesized, "GD32F103C8T6");
    }

    #[test]
    fn evaluates_all_five_clock_topologies_and_generates_authentic_code() {
        let cases: [(ChipPinoutSpec, ClockTopology, bool, &[&str], &str); 5] = [
            (
                bluepill_stm32f103c8_spec(),
                ClockTopology::Stm32Arm,
                true,
                &[
                    "HCLK",
                    "SysTick",
                    "APB1 / PCLK1",
                    "APB2 / PCLK2",
                    "USB / RNG",
                    "RTC",
                ],
                "pub const APB2_HZ:",
            ),
            (
                esp32_c3_spec(),
                ClockTopology::Esp32,
                true,
                &["CPU_CLK", "APB_CLK", "USB_JTAG", "RTC_SLOW"],
                "pub const CPU_CLK_HZ:",
            ),
            (
                rp2040_spec(),
                ClockTopology::Rp2xxx,
                true,
                &["CLK_SYS", "CLK_PERI", "CLK_USB", "CLK_ADC", "CLK_RTC"],
                "pub const CLK_USB_HZ: u32 = 48_000_000;",
            ),
            (
                atmega328p_spec(),
                ClockTopology::AvrMcs51,
                false,
                &["CPU_CLK", "IO_CLK", "ADC_CLK", "TIMER_CLK"],
                "pub const ADC_CLK_HZ:",
            ),
            (
                nrf52840_spec(),
                ClockTopology::NordicHfLf,
                false,
                &["HFCLK / CPU", "RADIO_CLK", "LFCLK / RTC"],
                "pub const LFCLK_HZ: u32 = 32_768;",
            ),
        ];

        for (spec, expected_topo, expected_pll, expected_domains, expected_const) in cases {
            assert_eq!(spec.clock.topology, expected_topo, "{}", spec.mcu);
            assert_eq!(spec.clock.topology.has_pll(), expected_pll, "{}", spec.mcu);
            let cfg = default_chip_config(&spec);
            let rep = evaluate_clock(&spec.clock, &cfg.clock);
            assert!(rep.is_valid(), "{}: {:?}", spec.mcu, rep.warnings);
            let names: Vec<&str> = rep.domains.iter().map(|d| d.name.as_str()).collect();
            assert_eq!(names, expected_domains, "{}", spec.mcu);
            assert!(
                rep.domains.iter().all(|d| d.within_spec),
                "{}: out-of-spec domain in {:?}",
                spec.mcu,
                rep.domains
            );
            let code = generate_board_init_rs(&spec, &cfg);
            assert!(
                code.contains(expected_const),
                "{}: expected `{expected_const}` in generated board_init.rs",
                spec.mcu
            );
            if expected_topo == ClockTopology::Esp32 {
                assert!(
                    !code.contains("APB2_HZ"),
                    "ESP32 board_init.rs must not emit STM32 APB2_HZ"
                );
            }
        }
    }
}
