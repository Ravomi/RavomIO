use super::*;

/// Calibrates the fastest zero-NACK I2C half-period and measures real end-to-end silicon FPS!
pub(super) fn run_hardware_fps_benchmark(
    oled: &mut OledDriver,
    screen: IRect,
    state: &mut AppState,
    focus_idx: usize,
) -> u32 {
    uart_write_str("\r\n================ REAL SILICON FPS BENCHMARK ================\r\n");
    let mut page_buf = [0u8; 128];

    // Raise OLED internal oscillator to max (~200+ Hz glass scan) for tear-free high-FPS test
    let _ = oled.set_display_clock(0xF0);

    // 1. Auto-calibrate fastest 100%-ACK open-drain half-period on the physical DuPont wiring
    let mut best_half_ns = 1250u32;
    for candidate_ns in [1250u32, 500, 250, 100, 0] {
        oled.bus_mut().set_half_period_ns(candidate_ns);
        let mut dmg = DamageList::<2>::with_bounds(screen);
        dmg.push(screen);
        let ok = render_mono_pages(&dmg, 64, Color::BLACK, &mut page_buf, oled, |c| {
            let _ = draw_c532_oled(c, screen, state, None, Input::default(), focus_idx, 0);
        })
        .is_ok();
        if ok {
            best_half_ns = candidate_ns;
        } else {
            let mut d = SysTickDelay;
            oled.bus_mut().set_half_period_ns(1250);
            d.delay_ms(2);
            break;
        }
    }

    // 2. Measure at 400 kHz Standard Fast-Mode (`half_period_ns = 1250`) AND Max ACKed Turbo Mode
    for &(label, half_ns) in &[
        ("400kHz Fast-Mode", 1250u32),
        ("Max Zero-NACK Turbo", best_half_ns),
    ] {
        oled.bus_mut().set_half_period_ns(half_ns);

        // Workload A: Full 128x64 UI redraw (1024 B/frame, 8 pages)
        let mut full_dmg = DamageList::<2>::with_bounds(screen);
        full_dmg.push(screen);
        let mut bar_rect = IRect::EMPTY;
        let mut hdr_rect = IRect::EMPTY;
        let full_frames = 40u32;
        let t0 = now_us();
        for i in 0..full_frames {
            state.progress_px = (i * 3) % 122;
            let _ = render_mono_pages(&full_dmg, 64, Color::BLACK, &mut page_buf, oled, |c| {
                let s = draw_c532_oled(c, screen, state, None, Input::default(), focus_idx, 0);
                bar_rect = s.bar_rect;
                hdr_rect = s.hdr_rect;
            });
        }
        let full_us = (now_us() - t0).max(1);
        let full_fps = ((full_frames as u64) * 1_000_000 / full_us) as u32;

        // Workload B: Header label counter update (1-2 pages, ~96 B/frame)
        let mut lbl_dmg = DamageList::<2>::with_bounds(screen);
        lbl_dmg.push(IRect::new(hdr_rect.x0, hdr_rect.y0, 96, hdr_rect.height()));
        let lbl_frames = 120u32;
        let t1 = now_us();
        for i in 0..lbl_frames {
            state.live_fps = 100 + i;
            let _ = render_mono_pages(&lbl_dmg, 64, Color::BLACK, &mut page_buf, oled, |c| {
                let _ = draw_c532_oled(c, screen, state, None, Input::default(), focus_idx, 0);
            });
        }
        let lbl_us = (now_us() - t1).max(1);
        let lbl_fps = ((lbl_frames as u64) * 1_000_000 / lbl_us) as u32;

        // Workload C: Progress bar +-1px delta (`IRect::bar_damage`, 1-2 pages x 1 byte!)
        let bar_frames = 240u32;
        let mut prev = 0u32;
        let mut dir = 1i32;
        let mut last_bar_bytes = 0u32;
        let t2 = now_us();
        for _ in 0..bar_frames {
            let next_i = prev as i32 + dir;
            let next = if next_i >= 120 {
                dir = -1;
                120
            } else if next_i <= 0 {
                dir = 1;
                0
            } else {
                next_i as u32
            };
            state.progress_px = next;
            let mut bd = DamageList::<2>::with_bounds(screen);
            if let Some(r) = bar_rect.bar_damage(prev, next) {
                bd.push(r);
            }
            if let Ok(st) = render_mono_pages(&bd, 64, Color::BLACK, &mut page_buf, oled, |c| {
                let _ = draw_c532_oled(c, screen, state, None, Input::default(), focus_idx, 0);
            }) {
                last_bar_bytes = st.bytes;
            }
            prev = next;
        }
        let bar_us = (now_us() - t2).max(1);
        let bar_fps = ((bar_frames as u64) * 1_000_000 / bar_us) as u32;

        if half_ns == best_half_ns {
            state.full_max_fps = full_fps;
            state.bar_max_fps = bar_fps;
            state.live_fps = full_fps;
        }

        let mut line = FixedText::<128>::new();
        line.push_str("[BENCH ");
        line.push_str(label);
        line.push_str(" half=");
        line.push_u32(half_ns);
        line.push_str("ns] Full(1024B)=");
        line.push_u32(full_fps);
        line.push_str(" FPS (");
        line.push_u32((full_us / full_frames as u64) as u32);
        line.push_str("us) | Label=");
        line.push_u32(lbl_fps);
        line.push_str(" FPS | +1px Bar(");
        line.push_u32(last_bar_bytes);
        line.push_str("B)=");
        line.push_u32(bar_fps);
        line.push_str(" FPS (");
        line.push_u32((bar_us / bar_frames as u64) as u32);
        line.push_str("us)\r\n");
        uart_write_str(line.as_str());
    }
    uart_write_str("============================================================\r\n");
    best_half_ns
}

pub(super) fn dump_ascii_preview(
    screen: IRect,
    state: &AppState,
    anim: &mut Animator<40, 12>,
    focus_idx: usize,
    raw_hex: bool,
) {
    struct AsciiDumpSink {
        page_buf_copy: [u8; 128],
    }
    impl MonoPageSink for AsciiDumpSink {
        type Error = Infallible;
        fn flush_page(&mut self, _page: u8, x0: i32, bytes: &[u8]) -> Result<(), Self::Error> {
            let start = x0 as usize;
            self.page_buf_copy[start..start + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
    }

    if raw_hex {
        // Lossless dump: one `RAW <page> <256 hex chars>` line per SH1106 page (LSB = top row).
        uart_write_str("\r\n+--- OLED 128x64 RAW PAGES ---+\r\n");
    } else {
        uart_write_str("\r\n+--- OLED 128x64 LIVE MIRROR (64x32 2x2 blocks) ---+\r\n");
    }
    let mut page_buf = [0u8; 128];
    let mut sink = AsciiDumpSink {
        page_buf_copy: [0u8; 128],
    };
    let clear = if state.inverted {
        Color::WHITE
    } else {
        Color::BLACK
    };

    for page in 0..8u8 {
        let page_rect = IRect::new(0, (page as i32) * 8, 128, 8);
        let mut dmg = DamageList::<1>::new();
        dmg.push(page_rect);
        let _ = render_mono_pages(
            &dmg,
            64,
            clear,
            &mut page_buf,
            &mut sink,
            |c: &mut MonoPageBuffer<'_>| {
                let _ =
                    draw_c532_oled(c, screen, state, Some(anim), Input::default(), focus_idx, 0);
            },
        );
        if raw_hex {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            uart_write_str("RAW ");
            uart_write_byte(b'0' + page);
            uart_write_byte(b' ');
            for &b in &sink.page_buf_copy {
                uart_write_byte(HEX[(b >> 4) as usize]);
                uart_write_byte(HEX[(b & 0xF) as usize]);
            }
            uart_write_str("\r\n");
            continue;
        }
        for pair in 0..4usize {
            uart_write_byte(b'|');
            let y_top = pair * 2;
            let y_bot = y_top + 1;
            for bx in 0..64usize {
                let c0 = sink.page_buf_copy[bx * 2];
                let c1 = sink.page_buf_copy[bx * 2 + 1];
                let top_on = ((c0 >> y_top) & 1) != 0 || ((c1 >> y_top) & 1) != 0;
                let bot_on = ((c0 >> y_bot) & 1) != 0 || ((c1 >> y_bot) & 1) != 0;
                let ch = match (top_on, bot_on) {
                    (true, true) => b'#',
                    (true, false) => b'^',
                    (false, true) => b'_',
                    (false, false) => b' ',
                };
                uart_write_byte(ch);
            }
            uart_write_str("|\r\n");
        }
    }
    uart_write_str("+----------------------------------------------------------------+\r\n");
}

pub(super) fn log_stats(prefix: &str, stats: FrameStats, i2c_ok: bool) {
    let mut line = FixedText::<96>::new();
    line.push_str(prefix);
    line.push_str(" flushes=");
    line.push_u32(stats.flushes);
    line.push_str(" bytes=");
    line.push_u32(stats.bytes);
    line.push_str(if i2c_ok {
        " i2c=ACK\r\n"
    } else {
        " i2c=ERR\r\n"
    });
    uart_write_str(line.as_str());
}
