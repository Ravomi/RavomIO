use ravomio_core::{
    BOARD,
    int01::{
        BaselineSpec, CandidateSpec, DiffStage, Int01Manifest, ReplayResult,
        compare_replay_results, cross_check_isolated_candidate, scaffold_isolated_candidate,
        snapshot_tree,
    },
    scaffold,
};
use ravomio_ui::{
    DamageList, DisplaySink, FixedText, FrameInput, IRect, InputTracker, PalEvent, Rgb565, Style,
    Theme, Tone, Ui, render_strips,
};
use std::{fs, path::Path, process::Command};

const WIDTH: i32 = 284;
const HEIGHT: i32 = 240;

struct MemoryRgb565Sink {
    pixels: Vec<u16>,
}

impl MemoryRgb565Sink {
    fn new() -> Self {
        Self {
            pixels: vec![0; (WIDTH * HEIGHT) as usize],
        }
    }
}

impl DisplaySink<Rgb565> for MemoryRgb565Sink {
    type Error = core::convert::Infallible;

    fn flush(&mut self, rect: IRect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
        let w = rect.width() as usize;
        for row in 0..rect.height() as usize {
            let y = rect.y0 as usize + row;
            for col in 0..w {
                let x = rect.x0 as usize + col;
                self.pixels[y * WIDTH as usize + x] = pixels[row * w + col].0;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ControlPanelState {
    battery_pct: u8,
    brightness_pct: i32,
    connected: bool,
    disconnect_notice: bool,
    reconnect_verified: bool,
    user_confirmed: bool,
    write_count: u32,
    focus_index: usize,
}

impl Default for ControlPanelState {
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

#[derive(Debug, Clone, Copy)]
enum PanelEvent {
    BatteryDrop(u8),
    FocusBrightness,
    AdjustBrightness(i32),
    DisconnectNotice,
    Reconnect,
    FocusConfirm,
    UserConfirm,
}

fn render_panel_frame(
    state: &ControlPanelState,
    sink: &mut MemoryRgb565Sink,
    input: FrameInput,
) -> bool {
    let screen = IRect::new(0, 0, WIDTH, HEIGHT);
    let mut damage = DamageList::<1>::with_bounds(screen);
    damage.push(screen);
    let mut strip = [Rgb565::BLACK; WIDTH as usize * 4];
    let mut confirmed = false;

    let mut bat = FixedText::<24>::new();
    bat.push_str("Battery: ")
        .push_u32(state.battery_pct.into())
        .push_str("%");
    let mut bri = FixedText::<24>::new();
    bri.push_str("Brightness: ")
        .push_u32(state.brightness_pct.max(0) as u32)
        .push_str("%");

    render_strips(&damage, Theme::DARK.bg, &mut strip, sink, |canvas| {
        let mut ui = Ui::new(canvas, screen, Theme::DARK, input.ui).with_focus(state.focus_index);
        ui.col(Style::column().p(14).gap(10).w(WIDTH).h(HEIGHT), |ui| {
            ui.heading("Control Panel");
            let bat_tone = if state.battery_pct <= 10 {
                Tone::Danger
            } else {
                Tone::Success
            };
            ui.badge(bat.as_str(), bat_tone);
            ui.label(bri.as_str());
            let mut slider_val = state.brightness_pct;
            ui.slider(248, &mut slider_val, 0..=100);
            if state.disconnect_notice {
                ui.alert(Tone::Warning, "Disconnected", "Reconnect before confirm");
            } else if state.reconnect_verified {
                ui.badge("Reconnected: state ok", Tone::Info);
            }
            if ui.button("Confirm", Style::new().w(248).h(32)).clicked() {
                confirmed = true;
            }
        });
    })
    .unwrap();

    confirmed
}

fn run_control_panel_replay(script: &[PanelEvent]) -> ReplayResult {
    let mut state = ControlPanelState::default();
    let mut tracker = InputTracker::new();
    tracker.sync_focusable_count(2);
    let mut sink = MemoryRgb565Sink::new();

    for &event in script {
        let mut input = FrameInput {
            focus_index: tracker.focus_index(),
            ..FrameInput::default()
        };
        match event {
            PanelEvent::BatteryDrop(pct) => {
                state.battery_pct = pct;
            }
            PanelEvent::FocusBrightness => {
                state.focus_index = 0;
            }
            PanelEvent::AdjustBrightness(delta) => {
                if state.connected && !state.disconnect_notice {
                    state.brightness_pct = (state.brightness_pct + delta).clamp(0, 100);
                    state.write_count += 1;
                }
            }
            PanelEvent::DisconnectNotice => {
                state.connected = false;
                state.disconnect_notice = true;
            }
            PanelEvent::Reconnect => {
                state.connected = true;
                state.disconnect_notice = false;
                state.reconnect_verified = true;
            }
            PanelEvent::FocusConfirm => {
                state.focus_index = 1;
                tracker.apply_event(PalEvent::FocusNext, &mut input);
            }
            PanelEvent::UserConfirm => {
                tracker.apply_event(PalEvent::Confirm, &mut input);
            }
        }

        let clicked = render_panel_frame(&state, &mut sink, input);
        if clicked && state.connected && !state.disconnect_notice && !state.user_confirmed {
            state.user_confirmed = true;
            state.write_count += 1;
        }
    }

    // Final settled render after confirm state update.
    let final_input = FrameInput {
        focus_index: tracker.focus_index(),
        ..FrameInput::default()
    };
    let _ = render_panel_frame(&state, &mut sink, final_input);

    ReplayResult {
        write_count: state.write_count,
        focus_index: state.focus_index,
        battery_pct: state.battery_pct,
        brightness_pct: state.brightness_pct,
        connected: state.connected,
        disconnect_notice: state.disconnect_notice,
        reconnect_verified: state.reconnect_verified,
        user_confirmed: state.user_confirmed,
        framebuffer_rgb565: sink.pixels,
    }
}

fn shared_control_panel_script() -> Vec<PanelEvent> {
    vec![
        PanelEvent::BatteryDrop(9),
        PanelEvent::FocusBrightness,
        PanelEvent::AdjustBrightness(15),
        PanelEvent::DisconnectNotice,
        PanelEvent::AdjustBrightness(10),
        PanelEvent::UserConfirm,
        PanelEvent::Reconnect,
        PanelEvent::FocusConfirm,
        PanelEvent::UserConfirm,
    ]
}

fn workspace_ui_crate() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui")
}

#[test]
fn int01_candidate_provenance_replay_cross_build_and_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let baseline_dir = temp.path().join("baseline-dashboard");
    let candidate_dir = temp.path().join("int01-candidate");
    let target_dir = temp.path().join("target-rv32");

    // 1. Default `mio new --ui` template stays intact (Advance/Reset dashboard, embedded runtime).
    scaffold(&baseline_dir, BOARD.into(), false, true).unwrap();
    let baseline_view = fs::read_to_string(baseline_dir.join("src/view.rs")).unwrap();
    assert!(baseline_view.contains("Advance"));
    assert!(baseline_view.contains("Reset"));
    let baseline_before = snapshot_tree(&baseline_dir).unwrap();

    // 2. Pin candidate Mio metadata (source, version, commit, features, license, limitations).
    let manifest = Int01Manifest {
        baseline: BaselineSpec::default(),
        candidate: CandidateSpec {
            source: "https://github.com/Ravomi/Mio".into(),
            version: "0.1.0".into(),
            commit: "pinned-local-eval".into(),
            features: vec!["software-strips".into()],
            license: "Apache-2.0".into(),
            known_limitations: "Isolated INT-01 evaluation; default --ui remains embedded".into(),
        },
    };
    scaffold_isolated_candidate(&candidate_dir, &manifest, &workspace_ui_crate(), &[]).unwrap();

    let saved_toml = fs::read_to_string(candidate_dir.join("int01-candidate.toml")).unwrap();
    let parsed: Int01Manifest = toml::from_str(&saved_toml).unwrap();
    assert_eq!(parsed, manifest);

    // 3. Target cross-build on riscv32imc-unknown-none-elf for the isolated candidate.
    cross_check_isolated_candidate(&candidate_dir, &target_dir, true).unwrap();

    // 4. Deterministic host replay of the shared control-panel test case.
    let script = shared_control_panel_script();
    let baseline_replay = run_control_panel_replay(&script);
    assert_eq!(baseline_replay.battery_pct, 9);
    assert_eq!(baseline_replay.brightness_pct, 65);
    assert!(baseline_replay.connected);
    assert!(!baseline_replay.disconnect_notice);
    assert!(baseline_replay.reconnect_verified);
    assert!(baseline_replay.user_confirmed);
    assert_eq!(baseline_replay.write_count, 2);
    assert_eq!(baseline_replay.focus_index, 1);

    let candidate_replay = run_control_panel_replay(&script);
    let baseline_after = snapshot_tree(&baseline_dir).unwrap();
    let report = compare_replay_results(
        &baseline_replay,
        &candidate_replay,
        baseline_before == baseline_after,
    );
    assert!(report.passed, "expected matching replay: {report:?}");
    assert!(report.first_diff.is_none());
    assert!(report.baseline_preserved);

    // 5. Incompatible candidate fails target cross-build while preserving baseline template.
    let bad_candidate_dir = temp.path().join("int01-bad-candidate");
    scaffold_isolated_candidate(
        &bad_candidate_dir,
        &manifest,
        &workspace_ui_crate(),
        &["nonexistent-mio-feature"],
    )
    .unwrap();
    let bad_check = cross_check_isolated_candidate(&bad_candidate_dir, &target_dir, true);
    assert!(bad_check.is_err(), "incompatible feature must fail cross-check");

    // Verify baseline embedded runtime still cross-checks cleanly and is byte-for-byte preserved.
    let baseline_after_fallback = snapshot_tree(&baseline_dir).unwrap();
    assert_eq!(baseline_before, baseline_after_fallback);
    let baseline_ui_check = Command::new("cargo")
        .current_dir(baseline_dir.join("runtime"))
        .env("CARGO_TARGET_DIR", &target_dir)
        .args(["check", "-p", "ravomio-ui", "--target", ravomio_core::TARGET, "--offline"])
        .output()
        .unwrap();
    assert!(
        baseline_ui_check.status.success(),
        "fallback baseline runtime check failed: {}",
        String::from_utf8_lossy(&baseline_ui_check.stderr)
    );
}

#[test]
fn int01_comparison_reports_first_diff_stage_and_preserves_baseline() {
    let baseline = run_control_panel_replay(&shared_control_panel_script());

    let mut diff_writes = baseline.clone();
    diff_writes.write_count += 1;
    let r1 = compare_replay_results(&baseline, &diff_writes, true);
    assert!(!r1.passed);
    assert_eq!(r1.first_diff.unwrap().stage, DiffStage::BusinessWrites);

    let mut diff_focus = baseline.clone();
    diff_focus.focus_index = 0;
    let r2 = compare_replay_results(&baseline, &diff_focus, true);
    assert!(!r2.passed);
    assert_eq!(r2.first_diff.unwrap().stage, DiffStage::FocusState);

    let mut diff_values = baseline.clone();
    diff_values.brightness_pct = 75;
    let r3 = compare_replay_results(&baseline, &diff_values, true);
    assert!(!r3.passed);
    assert_eq!(r3.first_diff.unwrap().stage, DiffStage::FinalValues);

    let mut diff_image = baseline.clone();
    diff_image.framebuffer_rgb565[42] ^= 0xFFFF;
    let r4 = compare_replay_results(&baseline, &diff_image, true);
    assert!(!r4.passed);
    let d4 = r4.first_diff.unwrap();
    assert_eq!(d4.stage, DiffStage::ReferenceImage);
    assert!(d4.detail.contains("42"));
}

#[test]
fn int01_candidate_requires_non_empty_provenance() {
    let mut spec = CandidateSpec {
        source: "https://github.com/Ravomi/Mio".into(),
        version: "0.1.0".into(),
        commit: "abc1234".into(),
        features: vec![],
        license: "Apache-2.0".into(),
        known_limitations: "none".into(),
    };
    assert!(spec.validate().is_ok());

    spec.commit.clear();
    assert!(spec.validate().is_err());
}
