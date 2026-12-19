use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Provenance record for the embedded baseline UI runtime (`mio new --ui`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineSpec {
    pub runtime: String,
    pub version: String,
    pub license: String,
}

impl Default for BaselineSpec {
    fn default() -> Self {
        Self {
            runtime: "embedded:ravomio-ui".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            license: "Apache-2.0 (derived from CPUI v0.3.0)".into(),
        }
    }
}

/// Pinned provenance record for an optional candidate Mio engine integration (INT-01).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateSpec {
    pub source: String,
    pub version: String,
    pub commit: String,
    pub features: Vec<String>,
    pub license: String,
    pub known_limitations: String,
}

impl CandidateSpec {
    /// Validates that all required INT-01 provenance fields are explicitly recorded.
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.source.trim().is_empty(), "INT-01 candidate source must not be empty");
        ensure!(!self.version.trim().is_empty(), "INT-01 candidate version must not be empty");
        ensure!(!self.commit.trim().is_empty(), "INT-01 candidate commit must not be empty");
        ensure!(!self.license.trim().is_empty(), "INT-01 candidate license must not be empty");
        ensure!(
            !self.known_limitations.trim().is_empty(),
            "INT-01 candidate known_limitations must be recorded"
        );
        Ok(())
    }
}

/// Combined manifest written to `int01-candidate.toml` in the isolated verification project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Int01Manifest {
    pub baseline: BaselineSpec,
    pub candidate: CandidateSpec,
}

/// Ordered verification stages; failures report the first differing stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffStage {
    Provenance,
    IsolatedScaffold,
    HostReplay,
    TargetCrossBuild,
    BusinessWrites,
    FocusState,
    FinalValues,
    ReferenceImage,
}

impl DiffStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provenance => "provenance",
            Self::IsolatedScaffold => "isolated_scaffold",
            Self::HostReplay => "host_replay",
            Self::TargetCrossBuild => "target_cross_build",
            Self::BusinessWrites => "business_writes",
            Self::FocusState => "focus_state",
            Self::FinalValues => "final_values",
            Self::ReferenceImage => "reference_image",
        }
    }
}

/// First observed divergence or incompatibility during INT-01 verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstDiff {
    pub stage: DiffStage,
    pub detail: String,
}

/// Deterministic host-replay output for the shared INT-01 control-panel test case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayResult {
    pub write_count: u32,
    pub focus_index: usize,
    pub battery_pct: u8,
    pub brightness_pct: i32,
    pub connected: bool,
    pub disconnect_notice: bool,
    pub reconnect_verified: bool,
    pub user_confirmed: bool,
    pub framebuffer_rgb565: Vec<u16>,
}

/// Outcome of comparing baseline vs candidate INT-01 runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonReport {
    pub passed: bool,
    pub first_diff: Option<FirstDiff>,
    pub baseline_preserved: bool,
}

/// Compares baseline and candidate replay results in PRD INT-01 order:
/// business writes -> focus state -> final values -> same-format reference image.
pub fn compare_replay_results(
    baseline: &ReplayResult,
    candidate: &ReplayResult,
    baseline_preserved: bool,
) -> ComparisonReport {
    let first_diff = if baseline.write_count != candidate.write_count {
        Some(FirstDiff {
            stage: DiffStage::BusinessWrites,
            detail: format!(
                "write_count mismatch: baseline={}, candidate={}",
                baseline.write_count, candidate.write_count
            ),
        })
    } else if baseline.focus_index != candidate.focus_index {
        Some(FirstDiff {
            stage: DiffStage::FocusState,
            detail: format!(
                "focus_index mismatch: baseline={}, candidate={}",
                baseline.focus_index, candidate.focus_index
            ),
        })
    } else if (
        baseline.battery_pct,
        baseline.brightness_pct,
        baseline.connected,
        baseline.disconnect_notice,
        baseline.reconnect_verified,
        baseline.user_confirmed,
    ) != (
        candidate.battery_pct,
        candidate.brightness_pct,
        candidate.connected,
        candidate.disconnect_notice,
        candidate.reconnect_verified,
        candidate.user_confirmed,
    ) {
        Some(FirstDiff {
            stage: DiffStage::FinalValues,
            detail: format!(
                "final values mismatch: baseline=(bat={}, bri={}, conn={}, disc={}, reconn={}, conf={}), candidate=(bat={}, bri={}, conn={}, disc={}, reconn={}, conf={})",
                baseline.battery_pct,
                baseline.brightness_pct,
                baseline.connected,
                baseline.disconnect_notice,
                baseline.reconnect_verified,
                baseline.user_confirmed,
                candidate.battery_pct,
                candidate.brightness_pct,
                candidate.connected,
                candidate.disconnect_notice,
                candidate.reconnect_verified,
                candidate.user_confirmed,
            ),
        })
    } else if baseline.framebuffer_rgb565 != candidate.framebuffer_rgb565 {
        let detail = if baseline.framebuffer_rgb565.len() != candidate.framebuffer_rgb565.len() {
            format!(
                "reference image length mismatch: baseline={}, candidate={}",
                baseline.framebuffer_rgb565.len(),
                candidate.framebuffer_rgb565.len()
            )
        } else if let Some((idx, (b, c))) = baseline
            .framebuffer_rgb565
            .iter()
            .zip(candidate.framebuffer_rgb565.iter())
            .enumerate()
            .find(|(_, (b, c))| b != c)
        {
            format!(
                "reference image pixel mismatch at index {idx}: baseline=0x{b:04X}, candidate=0x{c:04X}"
            )
        } else {
            "reference image mismatch".into()
        };
        Some(FirstDiff {
            stage: DiffStage::ReferenceImage,
            detail,
        })
    } else {
        None
    };

    ComparisonReport {
        passed: first_diff.is_none() && baseline_preserved,
        first_diff,
        baseline_preserved,
    }
}

/// Captures a deterministic snapshot of all files under `root` for fallback preservation checks.
pub fn snapshot_tree(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(cur)?
            .map(|e| e.map(|entry| entry.path()))
            .collect::<std::result::Result<_, _>>()?;
        entries.sort();
        for p in entries {
            if p.is_dir() {
                if p.file_name().and_then(|n| n.to_str()) == Some("target") {
                    continue;
                }
                walk(base, &p, out)?;
            } else {
                out.insert(p.strip_prefix(base)?.to_path_buf(), fs::read(&p)?);
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// Generates an isolated INT-01 candidate verification crate in `candidate_dir` without touching
/// the default `mio new --ui` template or any existing baseline project.
pub fn scaffold_isolated_candidate(
    candidate_dir: &Path,
    manifest: &Int01Manifest,
    ui_crate_path: &Path,
    extra_cargo_features: &[&str],
) -> Result<()> {
    manifest.candidate.validate()?;
    ensure!(
        !candidate_dir.exists(),
        "isolated candidate dir {} already exists",
        candidate_dir.display()
    );
    fs::create_dir_all(candidate_dir.join("src"))?;
    fs::create_dir_all(candidate_dir.join(".cargo"))?;

    let manifest_toml = toml::to_string_pretty(manifest)?;
    fs::write(candidate_dir.join("int01-candidate.toml"), manifest_toml)?;

    let features_list = extra_cargo_features
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let ui_path_escaped = ui_crate_path
        .canonicalize()
        .with_context(|| format!("canonicalize {}", ui_crate_path.display()))?
        .to_string_lossy()
        .replace('\\', "/");

    let cargo_toml = format!(
        r#"[package]
name = "int01-candidate-verify"
version = "0.1.0"
edition = "2024"

[lib]
path = "src/lib.rs"

[dependencies]
ravomio-ui = {{ path = "{ui_path_escaped}", features = [{features_list}] }}

[workspace]
"#
    );
    fs::write(candidate_dir.join("Cargo.toml"), cargo_toml)?;
    fs::write(
        candidate_dir.join(".cargo/config.toml"),
        format!("[build]\ntarget = \"{}\"\n", crate::TARGET),
    )?;
    fs::write(
        candidate_dir.join("src/lib.rs"),
        ISOLATED_CANDIDATE_LIB_RS,
    )?;

    Ok(())
}

/// Cross-checks the isolated candidate crate for `riscv32imc-unknown-none-elf`.
pub fn cross_check_isolated_candidate(
    candidate_dir: &Path,
    target_dir: &Path,
    offline: bool,
) -> Result<()> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(candidate_dir)
        .env("CARGO_TARGET_DIR", target_dir)
        .args(["check", "--target", crate::TARGET]);
    if offline {
        cmd.arg("--offline");
    }
    let output = cmd.output().context("failed to spawn cargo check")?;
    if !output.status.success() {
        bail!(
            "target cross-check failed ({}): {}",
            crate::TARGET,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

const ISOLATED_CANDIDATE_LIB_RS: &str = r#"#![no_std]

use ravomio_ui::{
    DamageList, DisplaySink, FixedText, FrameInput, IRect, Rgb565, Style, Theme, Tone, Ui,
    render_strips,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPanel {
    pub battery_pct: u8,
    pub brightness_pct: i32,
    pub connected: bool,
    pub disconnect_notice: bool,
    pub reconnect_verified: bool,
    pub user_confirmed: bool,
    pub write_count: u32,
    pub focus_index: usize,
}

impl Default for ControlPanel {
    fn default() -> Self {
        Self {
            battery_pct: 100,
            brightness_pct: 50,
            connected: true,
            disconnect_notice: false,
            reconnect_verified: false,
            user_confirmed: false,
            write_count: 0,
            focus_index: 0,
        }
    }
}

pub fn render_control_panel<S: DisplaySink<Rgb565>>(
    panel: &ControlPanel,
    sink: &mut S,
    input: FrameInput,
) -> Result<bool, S::Error> {
    let screen = IRect::new(0, 0, 284, 240);
    let mut damage = DamageList::<1>::with_bounds(screen);
    damage.push(screen);
    let mut pixels = [Rgb565::BLACK; 284 * 4];
    let mut confirmed = false;

    let mut bat = FixedText::<24>::new();
    bat.push_str("Battery: ")
        .push_u32(panel.battery_pct.into())
        .push_str("%");
    let mut bri = FixedText::<24>::new();
    bri.push_str("Brightness: ")
        .push_u32(panel.brightness_pct.max(0) as u32)
        .push_str("%");

    render_strips(&damage, Theme::DARK.bg, &mut pixels, sink, |canvas| {
        let mut ui = Ui::new(canvas, screen, Theme::DARK, input.ui).with_focus(panel.focus_index);
        ui.col(Style::column().p(14).gap(10).w(284).h(240), |ui| {
            ui.heading("Control Panel");
            let bat_tone = if panel.battery_pct <= 10 {
                Tone::Danger
            } else {
                Tone::Success
            };
            ui.badge(bat.as_str(), bat_tone);
            ui.label(bri.as_str());
            let mut slider_val = panel.brightness_pct;
            ui.slider(248, &mut slider_val, 0..=100);
            if panel.disconnect_notice {
                ui.alert(Tone::Warning, "Disconnected", "Reconnect before confirm");
            } else if panel.reconnect_verified {
                ui.badge("Reconnected: state ok", Tone::Info);
            }
            if ui.button("Confirm", Style::new().w(248).h(32)).clicked() {
                confirmed = true;
            }
        });
    })?;

    Ok(confirmed)
}
"#;
