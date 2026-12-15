use super::*;
mod diagnostics;
use diagnostics::{dump_ascii_preview, log_stats, run_hardware_fps_benchmark};

const OLED_LIST_ITEMS_EN: [&str; 6] = [
    "1.STM32C532 144MHz",
    "2.SH1106 0x3D 94FPS",
    "3.RavomIO Animator",
    "4.298 Vector Icons",
    "5.128B Stack / 0Heap",
    "6.Smooth Glide List",
];

const OLED_LIST_ITEMS_ZH: [&str; 6] = [
    "1.波特律动 144MHz",
    "2.零堆内存 丝滑动画",
    "3.多字号抗锯齿中文",
    "4.双缓冲乒乓加速",
    "5.可视化拖拽设计器",
    "6.矢量图标库已就绪",
];

#[derive(Clone, Copy)]
struct AppState {
    custom_title: FixedText<20>,
    tab: usize,
    seg_mode: usize,
    bus_sel: usize,
    page_idx: usize,
    progress_px: u32,
    slider_val: i32,
    gauge_pct: u8,
    radio_mode: u8,
    zh_mode: bool,
    anim_on: bool,
    auto_run: bool,
    turbo_fps: bool,
    inverted: bool,
    drawer_open: bool,
    tree_open: bool,
    toast_open: bool,
    dialog_open: bool,
    selected_row: usize,
    scroll_row: usize,
    button_hits: u32,
    last_flush_bytes: u32,
    live_fps: u32,
    full_max_fps: u32,
    bar_max_fps: u32,
    wave_phase: u32,
    i2c_addr: u8,
}

#[derive(Clone, Copy)]
struct SceneOut {
    hdr_rect: IRect,
    bar_rect: IRect,
    focusable_count: usize,
    next: AppState,
    ran_bench: bool,
    mutated: bool,
}

fn draw_c532_oled<C: Canvas + ?Sized>(
    canvas: &mut C,
    screen: IRect,
    state: &AppState,
    anim: Option<&mut (dyn AnimContext + 'static)>,
    input: Input,
    focus_idx: usize,
    adjust_delta: i32,
) -> SceneOut {
    let theme = if state.inverted {
        Theme::MONO_LIGHT
    } else {
        Theme::MONO
    };

    let mut out = SceneOut {
        hdr_rect: IRect::EMPTY,
        bar_rect: IRect::EMPTY,
        focusable_count: 0,
        next: *state,
        ran_bench: false,
        mutated: false,
    };

    let mut ui = Ui::new(canvas, screen, theme, input)
        .with_focus(focus_idx)
        .with_adjust(adjust_delta);
    if state.zh_mode {
        ui = ui.with_font(&FONT_CJK_12_1BPP);
    }
    if let Some(a) = anim {
        ui = ui.with_animator(a);
    }

    let zh = state.zh_mode;

    // Zero outer border padding on 128x64 OLED so every single row fits inside y = 0..64 unclipped!
    ui.col(Style::new().gap(1).bg(theme.bg), |ui| {
        // y = 0..13 (zh) or 0..11 (en): Top CPUI 4-Tab Bar with gliding 2px underline!
        let tab_titles: [&str; 4] = if zh {
            ["主页", "控制", "树形", "表盘"]
        } else {
            ["DASH", "CTRL", "TREE", "DIAL"]
        };
        let tab_h = if zh { 13 } else { 11 };
        if ui
            .tabs(&tab_titles, &mut out.next.tab, 128, tab_h)
            .changed()
        {
            out.mutated = true;
        }

        match state.tab {
            0 => {
                // Row 1: Vector Icons + Live Telemetry Header (`y = 14..26` in zh = 12px)
                let hdr_h = if zh { 12 } else { 10 };
                out.hdr_rect = ui.row(Style::row().gap(2).h(hdr_h), |ui| {
                    ui.icon(IconName::Cpu, 10, theme.text);
                    if zh && state.custom_title.is_empty() {
                        ui.label("波特律动");
                        ui.with_scoped_font(&FONT_5X7, |ui| {
                            let mut fps_t = FixedText::<16>::new();
                            fps_t.push_u32(state.live_fps);
                            fps_t.push_str("FPS");
                            ui.label(fps_t.as_str());
                        });
                    } else {
                        ui.with_scoped_font(&FONT_5X7, |ui| {
                            let mut hdr = FixedText::<22>::new();
                            if !state.custom_title.is_empty() {
                                hdr.push_str(state.custom_title.as_str());
                            } else {
                                hdr.push_str("FPS:");
                                hdr.push_u32(state.live_fps);
                                hdr.push_str(" ");
                                hdr.push_u32(state.last_flush_bytes);
                                hdr.push_str("B 0x");
                                hdr.push_hex_u32(state.i2c_addr as u32, 2);
                            }
                            ui.label(hdr.as_str());
                        });
                    }
                    ui.icon(IconName::Wifi, 10, theme.text);
                });

                // Row 2 (`y = 27..39` in zh = 12px): Gliding Segmented + Bench + [中/EN] or [NXT]!
                // EN mode needs 14px so the 12px `中文` toggle label clears the 1px button border.
                let seg_h = if zh { 12 } else { 14 };
                ui.row(Style::row().gap(1).h(seg_h), |ui| {
                    let seg_labels: [&str; 3] = if zh {
                        ["自动", "极速", "通知"]
                    } else {
                        ["AUTO", "MAX", "TST"]
                    };
                    if ui
                        .segmented(&seg_labels, &mut out.next.seg_mode, 84, seg_h)
                        .changed()
                    {
                        out.next.auto_run = out.next.seg_mode == 0 || out.next.seg_mode == 1;
                        out.next.turbo_fps = out.next.seg_mode >= 1;
                        out.next.toast_open = out.next.seg_mode == 2;
                        out.mutated = true;
                    }
                    if ui
                        .icon_button(
                            IconName::Rocket,
                            "",
                            ButtonVariant::Primary,
                            Style::new().w(15).h(seg_h),
                        )
                        .clicked()
                    {
                        out.ran_bench = true;
                    }
                    let lang_lbl = if zh { "EN" } else { "中文" };
                    if !zh {
                        ui.set_font(&FONT_CJK_12_1BPP);
                    } else {
                        ui.set_font(&FONT_5X7);
                    }
                    if ui.button(lang_lbl, Style::new().w(27).h(seg_h)).clicked() {
                        out.next.zh_mode = !state.zh_mode;
                        out.mutated = true;
                    }
                    if zh {
                        ui.set_font(&FONT_CJK_12_1BPP);
                    } else {
                        ui.set_font(&FONT_5X7);
                    }
                });

                // Row 3 (`y = 40..47` in zh = 7px, 100% INSIDE OLED PAGE 5 `40..47` -> 1-Byte 6,500+ FPS delta!):
                out.bar_rect = ui.bar_framed(128, 7, state.progress_px, theme.border).rect;

                // Row 4 (`y = 48..63` in zh = 15px): Smooth pixel-gliding virtualized List!
                if zh {
                    let (_, hit) = ui.list(
                        &OLED_LIST_ITEMS_ZH,
                        state.selected_row % OLED_LIST_ITEMS_ZH.len(),
                        state.selected_row % OLED_LIST_ITEMS_ZH.len(),
                        1,
                        15,
                        Some(128),
                    );
                    if hit.is_some() {
                        out.next.selected_row = (state.selected_row + 1) % OLED_LIST_ITEMS_ZH.len();
                        out.mutated = true;
                    }
                } else {
                    let (_, hit) = ui.list(
                        &OLED_LIST_ITEMS_EN,
                        state.scroll_row,
                        state.selected_row,
                        2,
                        8,
                        Some(128),
                    );
                    if let Some(idx) = hit {
                        out.next.selected_row = idx;
                        out.mutated = true;
                    }
                }
            }
            1 => {
                ui.row(Style::row().gap(3).h(if zh { 14 } else { 11 }), |ui| {
                    if ui
                        .switch(if zh { "动画" } else { "ANIM" }, &mut out.next.anim_on)
                        .changed()
                    {
                        out.mutated = true;
                    }
                    if ui
                        .checkbox(if zh { "反色" } else { "INV" }, &mut out.next.inverted)
                        .changed()
                    {
                        out.mutated = true;
                    }
                    ui.with_scoped_font(&FONT_5X7, |ui| {
                        ui.avatar(
                            "QT",
                            if state.anim_on {
                                StatusState::Online
                            } else {
                                StatusState::Offline
                            },
                        );
                    });
                });

                ui.row(Style::row().gap(3).h(11), |ui| {
                    ui.icon(IconName::Settings, 10, theme.text);
                    if ui.slider(115, &mut out.next.slider_val, 0..=126).changed() {
                        out.next.progress_px = out.next.slider_val as u32;
                        out.next.gauge_pct = ((out.next.slider_val * 100) / 126) as u8;
                        out.mutated = true;
                    }
                });

                let bus_opts: [&str; 3] = if zh {
                    ["标准", "高速", "极速"]
                } else {
                    ["I2C 400K", "FM+ 1.5M", "TURBO MAX"]
                };
                if ui
                    .select(
                        if zh { "总线" } else { "BUS" },
                        &bus_opts,
                        &mut out.next.bus_sel,
                        128,
                    )
                    .changed()
                {
                    out.next.turbo_fps = out.next.bus_sel >= 1;
                    out.mutated = true;
                }

                ui.with_scoped_font(&FONT_5X7, |ui| {
                    if ui.pagination(&mut out.next.page_idx, 5, 128).changed() {
                        out.mutated = true;
                    }
                });
            }
            2 => {
                let drw_title = if zh {
                    "系统设置抽屉"
                } else {
                    "SYS DRAWER"
                };
                if ui
                    .collapsible(drw_title, &mut out.next.drawer_open, 15, |ui| {
                        ui.row(Style::row().gap(4).h(13), |ui| {
                            if ui
                                .radio(
                                    if zh { "标准" } else { "400K" },
                                    &mut out.next.radio_mode,
                                    0,
                                )
                                .changed()
                            {
                                out.next.turbo_fps = false;
                                out.mutated = true;
                            }
                            if ui
                                .radio(if zh { "极速" } else { "MAX" }, &mut out.next.radio_mode, 1)
                                .changed()
                            {
                                out.next.turbo_fps = true;
                                out.mutated = true;
                            }
                        });
                    })
                    .changed()
                {
                    out.mutated = true;
                }

                ui.row(Style::row().gap(2).h(14), |ui| {
                    ui.col(Style::new().w(78).h(14), |ui| {
                        if ui
                            .tree_item(
                                0,
                                if zh { "渲染核" } else { "UI" },
                                true,
                                &mut out.next.tree_open,
                                false,
                            )
                            .changed()
                        {
                            out.mutated = true;
                        }
                    });
                    if ui
                        .icon_button(
                            IconName::FloatingWindow,
                            if zh { "弹窗" } else { "DLG" },
                            ButtonVariant::Primary,
                            Style::new().w(48).h(14),
                        )
                        .clicked()
                    {
                        out.next.dialog_open = true;
                        out.mutated = true;
                    }
                });
            }
            _ => {
                ui.row(Style::row().gap(4).h(36), |ui| {
                    let mut pct_txt = FixedText::<8>::new();
                    pct_txt.push_u32(state.gauge_pct as u32);
                    pct_txt.push_str("%");
                    ui.with_scoped_font(&FONT_5X7, |ui| {
                        ui.gauge(36, state.gauge_pct, pct_txt.as_str());
                    });

                    ui.col(Style::new().w(88).h(36).gap(2), |ui| {
                        ui.row(Style::row().gap(2).h(13), |ui| {
                            let angle = ((state.wave_phase * 24) % 360) as f32;
                            ui.icon_rotated(IconName::Loader, 10, angle, theme.text);
                            ui.with_scoped_font(&FONT_5X7, |ui| {
                                if ui
                                    .button_variant(
                                        "+25%",
                                        ButtonVariant::Primary,
                                        Style::new().w(34).h(12),
                                    )
                                    .clicked()
                                {
                                    out.next.gauge_pct = match state.gauge_pct {
                                        0..=24 => 35,
                                        25..=49 => 65,
                                        50..=79 => 95,
                                        _ => 15,
                                    };
                                    out.mutated = true;
                                }
                            });
                            if ui
                                .button(if zh { "通知" } else { "TST" }, Style::new().w(36).h(13))
                                .clicked()
                            {
                                out.next.toast_open = !state.toast_open;
                                out.mutated = true;
                            }
                        });
                        ui.skeleton(88, 8, state.wave_phase);
                        let phase = state.wave_phase as i32;
                        ui.canvas_area(88, 11, |c, r, th| {
                            c.stroke_rect(r, 1, th.border);
                            let mid_y = r.y0 + r.height() / 2;
                            for dx in 1..(r.width() - 1) {
                                let t = (dx * 2 + phase * 3).rem_euclid(18);
                                let tri = if t < 9 { t - 4 } else { 13 - t };
                                let py = (mid_y + tri).clamp(r.y0 + 1, r.y1 - 2);
                                c.set_pixel(r.x0 + dx, py, th.accent);
                            }
                        });
                    });
                });

                ui.row(Style::row().gap(3).h(13), |ui| {
                    ui.badge(if zh { "零堆" } else { "0HEAP" }, Tone::Success);
                    ui.with_scoped_font(&FONT_5X7, |ui| {
                        let mut f_txt = FixedText::<18>::new();
                        f_txt.push_u32(state.full_max_fps);
                        f_txt.push_str("/");
                        f_txt.push_u32(state.bar_max_fps);
                        f_txt.push_str("FPS");
                        ui.label(f_txt.as_str());
                    });
                });
            }
        }
    });

    // Floating spring-animated Chinese/English Toast & Modal Dialog overlays!
    ui.toast(
        state.toast_open,
        Tone::Success,
        if zh {
            "中文动画同步成功！"
        } else {
            "RavomIO ANIM OK"
        },
        screen,
    );
    let dlg_act = ui.dialog(
        &mut out.next.dialog_open,
        if zh {
            "确认保存配置？"
        } else {
            "RavomIO MODAL"
        },
        if zh {
            "零堆内存渲染引擎"
        } else {
            "144MHz Zero-Heap"
        },
        screen,
    );
    if dlg_act != DialogAction::None {
        out.next.toast_open = dlg_act == DialogAction::Confirmed;
        out.mutated = true;
    }

    out.focusable_count = ui.focusable_count();
    out
}

type OledDriver = Ssd1306I2c<BitBangI2c<Stm32Pin, Stm32Pin, SysTickDelay>>;

fn parse_u32_ascii(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.saturating_mul(10).saturating_add((b - b'0') as u32);
    }
    Some(val)
}

/// Parses Desktop Simulator Hot-Reload packets (`!T:HELLO`, `!P:80`, `!I:1`, `!A:0`, `!M:0..3`).
fn apply_hot_sync_command(cmd: &[u8], state: &mut AppState) -> bool {
    if cmd.len() < 3 || cmd[0] != b'!' || cmd[2] != b':' {
        return false;
    }
    let arg = &cmd[3..];
    match cmd[1] {
        b'T' => {
            state.custom_title.clear();
            if let Ok(s) = core::str::from_utf8(arg) {
                state.custom_title.push_str(s);
            }
            true
        }
        b'P' => {
            if let Some(v) = parse_u32_ascii(arg) {
                state.progress_px = v.min(126);
                return true;
            }
            false
        }
        b'I' => {
            if let Some(v) = parse_u32_ascii(arg) {
                state.inverted = v != 0;
                return true;
            }
            false
        }
        b'A' => {
            if let Some(v) = parse_u32_ascii(arg) {
                state.auto_run = v != 0;
                return true;
            }
            false
        }
        b'M' => {
            if let Some(v) = parse_u32_ascii(arg) {
                state.tab = (v as usize).min(3);
                return true;
            }
            false
        }
        _ => false,
    }
}

pub(super) fn firmware_main() -> ! {
    init_clocks_uart_systick();
    let mut delay = SysTickDelay;
    let mut led_blue = Stm32Pin::new(GPIOE_BASE, 2).into_push_pull_output();
    let _ = led_blue.set_high();
    delay.delay_ms(40);

    uart_write_str("\r\n========================================================\r\n");
    uart_write_str(" RavomIO // STM32C532 + OLED\r\n");
    uart_write_str("========================================================\r\n");

    let mut wait_ticks = 0u32;
    let (layout, detected_addr) = loop {
        if let Some(found) = probe_oled_layout(&mut delay) {
            break found;
        }
        let phase = wait_ticks % 8;
        if phase == 0 || phase == 2 {
            let _ = led_blue.set_high();
        } else {
            let _ = led_blue.set_low();
        }
        wait_ticks = wait_ticks.wrapping_add(1);
        if wait_ticks.is_multiple_of(16) {
            uart_write_str("[WAIT] Probing OLED I2C on (SDA=PB2, SCL=PA7) or J2...\r\n");
        }
        delay.delay_ms(125);
    };

    let _ = led_blue.set_high();
    {
        let mut msg = FixedText::<96>::new();
        msg.push_str("[I2C] OLED ACK at 0x");
        msg.push_hex_u32(detected_addr as u32, 2);
        msg.push_str(" on ");
        msg.push_str(layout.name);
        msg.push_str("\r\n");
        uart_write_str(msg.as_str());
    }

    let scl = layout.scl.into_fast_push_pull_high();
    let sda = layout.sda.into_open_drain_pullup();
    let i2c = BitBangI2c::fast_mode_400khz(scl, sda, delay).with_clock_stretch(false);

    let mut pin_up = layout.up.into_input_pull(0b01);
    let mut pin_dn = layout.dn.into_input_pull(0b01);
    let mut pin_ok = layout.ok.into_input_pull(0b01);
    delay.delay_ms(2);

    let up_hi = pin_up.read_level();
    let dn_hi = pin_dn.read_level();
    let ok_hi = pin_ok.read_level();
    let active_low = up_hi && dn_hi && ok_hi;
    if !active_low {
        pin_up = pin_up.into_input_pull(0b10);
        pin_dn = pin_dn.into_input_pull(0b10);
        pin_ok = pin_ok.into_input_pull(0b10);
        delay.delay_ms(1);
    }

    let mut oled_cfg = OledConfig::sh1106_128x64();
    oled_cfg.i2c_addr = detected_addr;
    let mut oled = Ssd1306I2c::new(i2c, oled_cfg);
    let _ = oled.init();

    let keypad = if active_low {
        GpioKeypad::new_active_low(pin_dn, pin_up, pin_ok)
    } else {
        GpioKeypad::new_active_high(pin_dn, pin_up, pin_ok)
    };

    let screen = oled.bounds();
    let mut state = AppState {
        custom_title: FixedText::new(),
        tab: 0,
        seg_mode: 1,
        bus_sel: 2,
        page_idx: 0,
        progress_px: 64,
        slider_val: 72,
        gauge_pct: 76,
        radio_mode: 1,
        zh_mode: true,
        anim_on: true,
        auto_run: true,
        turbo_fps: true,
        inverted: false,
        drawer_open: false,
        tree_open: true,
        toast_open: false,
        dialog_open: false,
        selected_row: 0,
        scroll_row: 0,
        button_hits: 0,
        last_flush_bytes: 1024,
        live_fps: 0,
        full_max_fps: 0,
        bar_max_fps: 0,
        wave_phase: 0,
        i2c_addr: detected_addr,
    };

    // Run real-silicon FPS benchmark right on boot and lock onto max zero-NACK speed!
    let turbo_half_ns = run_hardware_fps_benchmark(&mut oled, screen, &mut state, 0);
    oled.bus_mut().set_half_period_ns(turbo_half_ns);

    let mut pal = EmbeddedPal::new(screen, oled, keypad, &CLOCK);
    let mut tracker = InputTracker::new();
    let mut animator = Animator::<40, 12>::new();

    let mut page_buf = [0u8; 128];
    let mut damage = DamageList::<12>::with_bounds(screen);

    animator.begin_frame(pal.now_ms());
    damage.push(screen);
    let mut last_scene = SceneOut {
        hdr_rect: IRect::EMPTY,
        bar_rect: IRect::EMPTY,
        focusable_count: 8,
        next: state,
        ran_bench: false,
        mutated: false,
    };
    if let Ok(stats) = render_mono_pages(
        &damage,
        64,
        Color::BLACK,
        &mut page_buf,
        pal.display(),
        |canvas| {
            last_scene = draw_c532_oled(
                canvas,
                screen,
                &state,
                Some(&mut animator),
                Input::default(),
                0,
                0,
            );
        },
    ) {
        state.last_flush_bytes = stats.bytes;
        log_stats("[FRAME:INIT]", stats, true);
    }
    tracker.sync_focusable_count(last_scene.focusable_count);
    damage.clear();

    uart_write_str(
        "[READY] Keys: 1/2/3/4 tabs | u/d/o/+/- | n=list | t=toast | c=drawer | m=dialog | g=gauge | b=bench | p=mirror\r\n",
    );

    let mut last_keypad_ms = pal.now_ms();
    let mut last_anim_ms = last_keypad_ms;
    let mut last_led_ms = last_keypad_ms;
    let mut fps_window_ms = last_keypad_ms;
    let mut fps_frames = 0u32;
    let mut led_on = true;
    let mut sweep_dir: i32 = 1;
    let mut prev_was_animating = false;

    let mut cmd_buf = [0u8; 40];
    let mut cmd_len = 0usize;
    let mut in_cmd_line = false;

    loop {
        let now = pal.now_ms();
        if elapsed_ms(now, last_led_ms) >= 500 {
            last_led_ms = now;
            led_on = !led_on;
            if led_on {
                let _ = led_blue.set_high();
            } else {
                let _ = led_blue.set_low();
            }
        }

        if !state.turbo_fps && elapsed_ms(now, last_anim_ms) < 15 {
            continue;
        }

        let mut frame = ravomio_ui::FrameInput::default();
        if elapsed_ms(now, last_keypad_ms) >= 15 {
            last_keypad_ms = now;
            if let Ok(polled) = tracker.poll_frame(&mut pal) {
                frame = polled;
            }
        } else {
            frame.focus_index = tracker.focus_index();
        }

        let mut hot_synced = false;
        let mut trigger_bench = false;

        while let Some(b) = uart_try_read_byte() {
            if in_cmd_line {
                if b == b'\n' || b == b'\r' {
                    if apply_hot_sync_command(&cmd_buf[..cmd_len], &mut state) {
                        hot_synced = true;
                    }
                    cmd_len = 0;
                    in_cmd_line = false;
                } else if cmd_len < cmd_buf.len() {
                    cmd_buf[cmd_len] = b;
                    cmd_len += 1;
                }
            } else if b == b'!' {
                in_cmd_line = true;
                cmd_buf[0] = b'!';
                cmd_len = 1;
            } else {
                match b {
                    b'd' | b's' => tracker.apply_event(PalEvent::FocusNext, &mut frame),
                    b'u' | b'w' => tracker.apply_event(PalEvent::FocusPrev, &mut frame),
                    b'o' | b'\r' | b' ' => tracker.apply_event(PalEvent::Confirm, &mut frame),
                    b'+' => tracker.apply_event(PalEvent::Adjust(4), &mut frame),
                    b'-' => tracker.apply_event(PalEvent::Adjust(-4), &mut frame),
                    b'1' => {
                        state.tab = 0;
                        hot_synced = true;
                    }
                    b'2' => {
                        state.tab = 1;
                        hot_synced = true;
                    }
                    b'3' => {
                        state.tab = 2;
                        hot_synced = true;
                    }
                    b'4' => {
                        state.tab = 3;
                        hot_synced = true;
                    }
                    b'n' => {
                        let next_sel = (state.selected_row + 1) % OLED_LIST_ITEMS_EN.len();
                        state.selected_row = next_sel;
                        state.scroll_row =
                            next_sel.saturating_sub(1).min(OLED_LIST_ITEMS_EN.len() - 2);
                        hot_synced = true;
                    }
                    b'z' => {
                        state.zh_mode = !state.zh_mode;
                        hot_synced = true;
                    }
                    b't' => {
                        state.toast_open = !state.toast_open;
                        hot_synced = true;
                    }
                    b'c' => {
                        state.drawer_open = !state.drawer_open;
                        hot_synced = true;
                    }
                    b'm' => {
                        state.dialog_open = !state.dialog_open;
                        hot_synced = true;
                    }
                    b'g' => {
                        state.gauge_pct = match state.gauge_pct {
                            0..=24 => 40,
                            25..=54 => 75,
                            55..=84 => 98,
                            _ => 18,
                        };
                        hot_synced = true;
                    }
                    b'b' => trigger_bench = true,
                    b'p' => dump_ascii_preview(
                        screen,
                        &state,
                        &mut animator,
                        tracker.focus_index(),
                        false,
                    ),
                    b'P' => dump_ascii_preview(
                        screen,
                        &state,
                        &mut animator,
                        tracker.focus_index(),
                        true,
                    ),
                    _ => {}
                }
            }
        }

        let mut full_dirty = hot_synced;
        let mut hdr_dirty = false;
        let old_progress = state.progress_px;

        if frame.interacted {
            state.button_hits = state.button_hits.wrapping_add(1);
            full_dirty = true;
        }

        if state.tab == 3 && elapsed_ms(now, last_anim_ms) >= 32 {
            last_anim_ms = now;
            state.wave_phase = state.wave_phase.wrapping_add(1);
            full_dirty = true;
        } else if state.tab == 0 {
            if frame.adjust_delta != 0 {
                let next = (state.progress_px as i32 + frame.adjust_delta).clamp(0, 126) as u32;
                state.progress_px = next;
            } else if state.auto_run && (state.turbo_fps || elapsed_ms(now, last_anim_ms) >= 16) {
                last_anim_ms = now;
                let mut next = state.progress_px as i32 + sweep_dir;
                if next >= 126 {
                    next = 126;
                    sweep_dir = -1;
                } else if next <= 0 {
                    next = 0;
                    sweep_dir = 1;
                }
                state.progress_px = next as u32;
            }
        }

        if elapsed_ms(now, fps_window_ms) >= 500 {
            let dt = elapsed_ms(now, fps_window_ms).max(1);
            state.live_fps = fps_frames.saturating_mul(1_000) / dt;
            fps_frames = 0;
            fps_window_ms = now;
            if state.tab == 0 && state.custom_title.is_empty() {
                hdr_dirty = true;
            }
        }

        damage.clear();
        // Collect dirty rects from widgets still mid-transition BEFORE `begin_frame` clears them!
        if animator.is_animating() && elapsed_ms(now, last_anim_ms) >= 12 {
            last_anim_ms = now;
            if state.tab == 2 {
                // Collapsible pushes siblings below it vertically, so refresh full 128x64 column cleanly
                damage.push(screen);
            } else {
                animator.collect_damage(&mut damage);
            }
        }

        if full_dirty || frame.redraw_requested {
            damage.push(screen);
        } else if state.tab == 0 {
            if hdr_dirty && !last_scene.hdr_rect.is_empty() {
                damage.push(last_scene.hdr_rect);
            }
            if state.progress_px != old_progress
                && let Some(bar_dmg) = last_scene
                    .bar_rect
                    .bar_damage(old_progress, state.progress_px)
            {
                damage.push(bar_dmg);
            }
        }

        if damage.is_empty() && !trigger_bench {
            if prev_was_animating && !animator.is_animating() {
                prev_was_animating = false;
                uart_write_str("[ANIM:SETTLED] transition complete -> 0 B/frame idle\r\n");
            }
            continue;
        }

        animator.set_motion_scale(if state.anim_on { 1.0 } else { 0.0 });
        animator.begin_frame(now);

        let clear = if state.inverted {
            Color::WHITE
        } else {
            Color::BLACK
        };

        let mut actions = last_scene;
        actions.next = state;
        actions.ran_bench = false;
        actions.mutated = false;
        let mut first_page = true;

        if !damage.is_empty() {
            // Note: on Tab 0 auto-sweep, feed `None` for bar-only delta frames so 3,358 FPS 1-px bar
            // sweep stays direct, and feed `Some(&mut animator)` on all interactive / multi-widget frames!
            let bar_only_fast = state.tab == 0
                && !full_dirty
                && !animator.is_animating()
                && !state.toast_open
                && !state.dialog_open;
            let res =
                render_mono_pages(&damage, 64, clear, &mut page_buf, pal.display(), |canvas| {
                    let ui_in = if first_page {
                        frame.ui
                    } else {
                        Input::default()
                    };
                    let adj = if first_page { frame.adjust_delta } else { 0 };
                    first_page = false;
                    let anim_opt: Option<&mut (dyn AnimContext + 'static)> = if bar_only_fast {
                        None
                    } else {
                        Some(&mut animator)
                    };
                    let scene = draw_c532_oled(
                        canvas,
                        screen,
                        &state,
                        anim_opt,
                        ui_in,
                        frame.focus_index,
                        adj,
                    );
                    actions.hdr_rect = scene.hdr_rect;
                    actions.bar_rect = scene.bar_rect;
                    actions.focusable_count = scene.focusable_count;
                    if scene.mutated {
                        actions.next = scene.next;
                        actions.mutated = true;
                    }
                    actions.ran_bench |= scene.ran_bench;
                });
            last_scene = actions;
            tracker.sync_focusable_count(last_scene.focusable_count);

            if let Ok(stats) = res {
                fps_frames = fps_frames.saturating_add(1);
                state.last_flush_bytes = stats.bytes;
                if hot_synced {
                    uart_write_str("[HOT-SYNC] OLED updated live\r\n");
                }
            }
        }

        let mut state_mutated = false;
        if last_scene.mutated {
            let old_turbo = state.turbo_fps;
            state = last_scene.next;
            if state.turbo_fps != old_turbo {
                pal.display()
                    .bus_mut()
                    .set_half_period_ns(if state.turbo_fps { turbo_half_ns } else { 1250 });
            }
            state_mutated = true;
        }
        if last_scene.ran_bench || trigger_bench {
            let saved_tab = state.tab;
            state.tab = 0;
            let best_ns =
                run_hardware_fps_benchmark(pal.display(), screen, &mut state, frame.focus_index);
            state.tab = saved_tab;
            pal.display()
                .bus_mut()
                .set_half_period_ns(if state.turbo_fps { best_ns } else { 1250 });
            state_mutated = true;
        }

        if state_mutated {
            let clear2 = if state.inverted {
                Color::WHITE
            } else {
                Color::BLACK
            };
            animator.set_motion_scale(if state.anim_on { 1.0 } else { 0.0 });
            animator.begin_frame(pal.now_ms());
            damage.clear();
            damage.push(screen);
            if let Ok(stats) = render_mono_pages(
                &damage,
                64,
                clear2,
                &mut page_buf,
                pal.display(),
                |canvas| {
                    last_scene = draw_c532_oled(
                        canvas,
                        screen,
                        &state,
                        Some(&mut animator),
                        Input::default(),
                        frame.focus_index,
                        0,
                    );
                },
            ) {
                state.last_flush_bytes = stats.bytes;
                tracker.sync_focusable_count(last_scene.focusable_count);
            }
        }
        prev_was_animating = prev_was_animating || animator.is_animating();
    }
}
