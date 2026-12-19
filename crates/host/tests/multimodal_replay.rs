//! Deterministic mixed physical + semantic multimodal replay tests on `OsPal`.

use ravomio_host::OsPal;
use ravomio_ui::pal::{
    AgentContext, AgentState, GestureDirection, GestureKind, InputTracker, Pal, PalEvent,
    VoiceIntent,
};
use ravomio_ui::{
    Color, DamageList, FrameInput, Rgb565, Style, Theme, Tone, Ui, render_strips,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplayResult {
    frames: Vec<FrameInput>,
    timestamps: Vec<u32>,
    switch_on: bool,
    slider_val: i32,
    action_count: u32,
    pixels: Vec<u32>,
}

fn run_scripted_session(script: &[(u32, PalEvent)]) -> ReplayResult {
    let mut pal = OsPal::new_virtual(160, 128, 0);
    let mut tracker = InputTracker::new();
    let mut strip = vec![Rgb565::BLACK; 160 * 128];

    let mut switch_on = false;
    let mut slider_val = 40i32;
    let mut action_count = 0u32;
    let mut frames = Vec::new();
    let mut timestamps = Vec::new();

    // Frame step = 16ms across 120ms total (8 frames)
    let mut cursor = 0usize;
    for step in 0..8u32 {
        let now = step * 16;
        pal.set_virtual_ms(now);
        while cursor < script.len() && script[cursor].0 <= now {
            pal.push_event(script[cursor].1);
            cursor += 1;
        }

        let frame = tracker.poll_frame(&mut pal).unwrap();
        let now_ms = pal.now_ms();
        timestamps.push(now_ms);
        frames.push(frame);

        let bounds = pal.screen_bounds();
        let mut dmg = DamageList::<8>::with_bounds(bounds);
        dmg.push(bounds);

        let mut focusable_count = 0usize;
        render_strips(&dmg, Color::BLACK, &mut strip, pal.display(), |c| {
            let mut ui = Ui::new(c, bounds, Theme::DARK, frame.ui)
                .with_focus(frame.focus_index)
                .with_adjust(frame.adjust_delta);
            ui.container(Style::column().p(4).gap(4), |ui| {
                let status = match frame.agent_state {
                    AgentState::Idle => ("IDLE", Tone::Neutral),
                    AgentState::Listening => ("LISTEN", Tone::Info),
                    AgentState::Thinking => ("THINK", Tone::Warning),
                    AgentState::Speaking => ("SPEAK", Tone::Success),
                };
                ui.badge(status.0, status.1);
                if ui.button("RUN", Style::new().w(48).h(14)).clicked() {
                    action_count += 1;
                }
                ui.switch("ARM", &mut switch_on);
                ui.slider(120, &mut slider_val, 0..=100);
            });
            focusable_count = ui.focusable_count();
        })
        .unwrap();
        tracker.sync_focusable_count(focusable_count);

        if let Some(VoiceIntent::Command(id)) = frame.voice_intent
            && id == 42
        {
            action_count += 10;
        }
    }

    ReplayResult {
        frames,
        timestamps,
        switch_on,
        slider_val,
        action_count,
        pixels: pal.framebuffer().pixels().to_vec(),
    }
}

#[test]
fn deterministic_mixed_physical_and_semantic_replay() {
    // Mixed sequence:
    // t=0ms:   physical FocusNext (0 -> 1: switch) + AgentContext::StateChanged(Listening)
    // t=16ms:  VoiceIntent::Confirm (toggles switch) + Gesture::Swipe(Right)
    // t=32ms:  AgentContext::FocusTarget(2) (slider) + physical Adjust(15)
    // t=48ms:  VoiceIntent::Adjust(-5) (slider: 40 + 15 - 5 = 50)
    // t=64ms:  physical PointerMove/Down/Up on "RUN" button (x=16, y=24) -> action_count += 1
    // t=80ms:  VoiceIntent::Command(42) -> action_count += 10
    // t=96ms:  AgentContext::StateChanged(Speaking)
    let script = [
        (0, PalEvent::FocusNext),
        (
            0,
            PalEvent::AgentContext(AgentContext::StateChanged(AgentState::Listening)),
        ),
        (
            16,
            PalEvent::VoiceIntent {
                intent: VoiceIntent::Confirm,
                confidence: 95,
            },
        ),
        (16, PalEvent::Gesture(GestureKind::Swipe(GestureDirection::Right))),
        (32, PalEvent::AgentContext(AgentContext::FocusTarget(2))),
        (32, PalEvent::Adjust(15)),
        (
            48,
            PalEvent::VoiceIntent {
                intent: VoiceIntent::Adjust(-5),
                confidence: 90,
            },
        ),
        (64, PalEvent::PointerMove { x: 16, y: 24 }),
        (64, PalEvent::PointerDown { x: 16, y: 24 }),
        (64, PalEvent::PointerUp { x: 16, y: 24 }),
        (
            80,
            PalEvent::VoiceIntent {
                intent: VoiceIntent::Command(42),
                confidence: 99,
            },
        ),
        (
            96,
            PalEvent::AgentContext(AgentContext::StateChanged(AgentState::Speaking)),
        ),
    ];

    let run_a = run_scripted_session(&script);
    let run_b = run_scripted_session(&script);

    assert_eq!(run_a.timestamps, vec![0, 16, 32, 48, 64, 80, 96, 112]);
    assert!(run_a.switch_on, "VoiceIntent::Confirm should toggle focused switch");
    assert_eq!(run_a.slider_val, 50, "physical Adjust(+15) + VoiceIntent::Adjust(-5)");
    assert_eq!(run_a.action_count, 11, "pointer click (+1) + VoiceIntent::Command(42) (+10)");
    assert_eq!(run_a.frames[0].agent_state, AgentState::Listening);
    assert_eq!(
        run_a.frames[1].gesture,
        Some(GestureKind::Swipe(GestureDirection::Right))
    );
    assert_eq!(run_a.frames[6].agent_state, AgentState::Speaking);

    // Deterministic bit-for-bit replay verification
    assert_eq!(run_a, run_b);
}
