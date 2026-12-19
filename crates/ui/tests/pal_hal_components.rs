use core::convert::Infallible;

use ravomio_ui::{
    AgentContext, AgentState, ButtonVariant, Canvas, Clock, Color, DamageList, EmbeddedPal,
    FixedText, GestureDirection, GestureKind, IRect, InputSource, InputTracker, MergedInput,
    MonoPageSink, Pal, PalError, PalEvent, Rgb565, StripBuffer, Style, Theme, Tone, Ui,
    VoiceIntent, render_mono_pages,
};

struct VecEvents {
    queue: Vec<PalEvent>,
}

impl InputSource for VecEvents {
    type Error = Infallible;

    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::Error> {
        if self.queue.is_empty() {
            Ok(None)
        } else {
            Ok(Some(self.queue.remove(0)))
        }
    }
}

struct DummyClock(u32);
impl Clock for DummyClock {
    fn now_ms(&self) -> u32 {
        self.0
    }
}

struct VecMonoSink {
    w: usize,
    pages: Vec<u8>,
}

impl VecMonoSink {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            pages: vec![0; (h / 8) * w],
        }
    }
}

impl MonoPageSink for VecMonoSink {
    type Error = Infallible;

    fn flush_page(&mut self, page: u8, x0: i32, bytes: &[u8]) -> Result<(), Self::Error> {
        assert!(x0 >= 0, "PageIter must clamp negative x0 to >= 0");
        let base = (page as usize) * self.w + (x0 as usize);
        self.pages[base..base + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}

#[test]
fn fixed_text_formats_without_core_fmt_and_respects_utf8_boundaries() {
    let mut txt = FixedText::<24>::new();
    txt.push_str("T=")
        .push_fixed_1dp(-425)
        .push_str("C ")
        .push_u32_padded(7, 3, b'0')
        .push_str(" 0x")
        .push_hex_u32(0x044F, 4);
    assert_eq!(txt.as_str(), "T=-42.5C 007 0x044F");

    let mut tiny = FixedText::<5>::new();
    tiny.push_str("你好!"); // '你' = 3 bytes, '好' = 3 bytes -> truncates cleanly at 3 bytes
    assert_eq!(tiny.as_str(), "你");
    assert_eq!(tiny.len(), 3);

    let mut min_i32 = FixedText::<16>::new();
    min_i32.push_i32(i32::MIN);
    assert_eq!(min_i32.as_str(), "-2147483648");
}

#[test]
fn negative_x_damage_clamps_safely_in_page_iter() {
    let mut sink = VecMonoSink::new(128, 64);
    let mut page_buf = [0u8; 128];
    let mut dmg = DamageList::<4>::new(); // unclipped DamageList
    dmg.push(IRect::new(-12, -5, 32, 16));
    let stats = render_mono_pages(&dmg, 64, Color::BLACK, &mut page_buf, &mut sink, |c| {
        c.fill_rect(IRect::new(0, 0, 20, 11), Color::WHITE);
    })
    .unwrap();
    // Clamped to x: 0..20 (20 cols) across pages 0 and 1 (2 pages) = 40 bytes
    assert_eq!(stats.flushes, 2);
    assert_eq!(stats.bytes, 40);
}

#[test]
fn pal_input_tracker_and_cpui_components_interact_cleanly() {
    let screen = IRect::new(0, 0, 280, 220);
    let events = VecEvents {
        queue: vec![
            PalEvent::FocusNext,
            PalEvent::FocusNext,
            PalEvent::FocusNext, // focus -> switch (tabs has 2 items: 0, 1; button: 2; switch: 3)
            PalEvent::Confirm,
            PalEvent::Adjust(5),
        ],
    };
    let mut pal = EmbeddedPal::new(
        screen,
        VecMonoSink::new(280, 224),
        events,
        DummyClock(1_234),
    );
    assert_eq!(pal.now_ms(), 1_234);

    let mut tracker = InputTracker::new();
    tracker.sync_focusable_count(8);
    let frame = tracker.poll_frame(&mut pal).unwrap();
    assert_eq!(frame.focus_index, 3);
    assert!(frame.ui.confirm);
    assert_eq!(frame.adjust_delta, 5);

    let mut buf = [Rgb565::BLACK; 280 * 220];
    let mut canvas = StripBuffer::new(screen, &mut buf).unwrap();

    let mut tab = 0usize;
    let mut sw_on = false;
    let mut chk_on = true;
    let mut radio_val = 0u8;
    let mut seg = 0usize;
    let mut slider_val = 50i32;
    let mut num_val = 10i32;
    let mut tog_on = false;

    {
        let mut ui = Ui::new(&mut canvas, screen, Theme::DARK, frame.ui)
            .with_focus(frame.focus_index)
            .with_adjust(frame.adjust_delta);
        ui.container(Style::column().p(6).gap(4), |ui| {
            ui.tabs(&["MAIN", "CFG"], &mut tab, 260, 16); // focus 0, 1
            ui.heading("CPUI Components");
            ui.badge("READY", Tone::Success);
            ui.kbd("OK");
            ui.button_variant("SAVE", ButtonVariant::Primary, Style::new().w(50).h(14)); // focus 2
            let sw_resp = ui.switch("Enable", &mut sw_on); // focus 3 -> focused & confirmed!
            assert!(sw_resp.clicked());
            assert!(sw_resp.changed());
            ui.checkbox("Verify", &mut chk_on); // focus 4
            ui.radio("A", &mut radio_val, 0); // focus 5
            ui.radio("B", &mut radio_val, 1); // focus 6
            ui.segmented(&["LO", "HI"], &mut seg, 120, 14); // focus 7, 8
            ui.slider(120, &mut slider_val, 0..=100);
            ui.number_input(&mut num_val, 0..=100, 5);
            ui.toggle("ARM", &mut tog_on, Style::new().w(44).h(14));
            ui.progress(120, 8, 75);
            ui.spinner(3);
            ui.steps(&["S1", "S2"], 1, 120);
            ui.alert(Tone::Info, "Status", "All Nominal");
            ui.table(&["K", "V"], &[["RAM", "0"]], 120, 10);
            ui.canvas_area(40, 10, |c, r, th| c.fill_rect(r, th.accent));
        });
    }
    assert!(sw_on, "focused switch must toggle on PalEvent::Confirm");

    // Verify PalError formatting
    let err: PalError<&str, &str> = PalError::Display("spi timeout");
    assert_eq!(format!("{err}"), "display error: spi timeout");
}

#[test]
fn multimodal_semantic_events_and_merged_input_dispatch_cleanly() {
    let physical = VecEvents {
        queue: vec![
            PalEvent::FocusNext,
            PalEvent::PointerMove { x: 12, y: 8 },
        ],
    };
    let semantic = VecEvents {
        queue: vec![
            PalEvent::AgentContext(AgentContext::StateChanged(AgentState::Listening)),
            PalEvent::VoiceIntent {
                intent: VoiceIntent::NavigateNext,
                confidence: 92,
            },
            PalEvent::VoiceIntent {
                intent: VoiceIntent::Adjust(3),
                confidence: 120, // clamps to 100
            },
            PalEvent::VoiceIntent {
                intent: VoiceIntent::Confirm,
                confidence: 88,
            },
            PalEvent::Gesture(GestureKind::Swipe(GestureDirection::Right)),
            PalEvent::AgentContext(AgentContext::SuggestAction(7)),
        ],
    };

    let merged = MergedInput::new(physical, semantic);
    let mut pal = EmbeddedPal::new(
        IRect::new(0, 0, 128, 64),
        VecMonoSink::new(128, 64),
        merged,
        DummyClock(500),
    );
    let mut tracker = InputTracker::new();
    tracker.sync_focusable_count(4);

    // Frame 1 drains both physical and semantic events from MergedInput
    let f1 = tracker.poll_frame(&mut pal).unwrap();
    assert_eq!(f1.focus_index, 2); // FocusNext (0->1) + VoiceIntent::NavigateNext (1->2)
    assert_eq!(f1.adjust_delta, 3);
    assert!(f1.ui.confirm);
    assert_eq!(f1.ui.pointer, Some((12, 8)));
    assert_eq!(f1.voice_intent, Some(VoiceIntent::Confirm));
    assert_eq!(f1.voice_confidence, 88);
    assert_eq!(f1.gesture, Some(GestureKind::Swipe(GestureDirection::Right)));
    assert_eq!(f1.agent_context, Some(AgentContext::SuggestAction(7)));
    assert_eq!(f1.agent_state, AgentState::Listening);
    assert!(f1.interacted);

    // Frame 2 with no new events clears per-frame semantic fields while preserving persistent state
    let f2 = tracker.poll_frame(&mut pal).unwrap();
    assert_eq!(f2.focus_index, 2);
    assert_eq!(f2.adjust_delta, 0);
    assert!(!f2.ui.confirm);
    assert_eq!(f2.voice_intent, None);
    assert_eq!(f2.voice_confidence, 0);
    assert_eq!(f2.gesture, None);
    assert_eq!(f2.agent_context, None);
    assert_eq!(f2.agent_state, AgentState::Listening);
    assert!(!f2.interacted);

    // AgentContext::FocusTarget wraps cleanly within focusable_count and updates AgentState
    pal.parts_mut()
        .1
        .parts_mut()
        .1
        .queue
        .push(PalEvent::AgentContext(AgentContext::FocusTarget(5)));
    pal.parts_mut()
        .1
        .parts_mut()
        .1
        .queue
        .push(PalEvent::AgentContext(AgentContext::StateChanged(
            AgentState::Idle,
        )));
    let f3 = tracker.poll_frame(&mut pal).unwrap();
    assert_eq!(f3.focus_index, 1); // 5 % 4 == 1
    assert_eq!(f3.agent_state, AgentState::Idle);
    assert_eq!(tracker.agent_state(), AgentState::Idle);
}
