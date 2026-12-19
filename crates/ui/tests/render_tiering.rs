use ravomio_ui::{
    AccelDmaBackend, AsyncDisplaySink, BudgetError, Canvas, ChromArt2dSim, Color, DamageList,
    DisplaySink, FONT_CJK_15_4BPP, IRect, Input, LowRamMonoPageBackend, LowRamStripBackend,
    MonoPageSink, RenderBackend, RenderProfile, RenderTier, Rgb565, Style, Theme, TierFrameStats,
    Tone, Ui,
};

// Compile-time static buffer budget checks
const PROFILE_A_STRIP: RenderProfile = RenderProfile::low_ram(4096);
const PROFILE_A_OLED: RenderProfile = RenderProfile::low_ram(128);
const PROFILE_B_PSRAM: RenderProfile = RenderProfile::accel_psram(16 * 1024, 2 * 1024 * 1024);

const _: () = {
    // 284 * 4 * 2 bytes = 2272 bytes <= 4096 bytes
    PROFILE_A_STRIP.assert_single_strip_budget::<Rgb565>(284 * 4);
    // 128 bytes <= 128 bytes
    PROFILE_A_OLED.assert_mono_page_budget(128);
    // Ping-pong 2 * (284 * 8) * 2 bytes = 9088 bytes <= 16 KiB + 2 MiB
    PROFILE_B_PSRAM.assert_ping_pong_budget::<Rgb565>(284 * 8, 284 * 8);
};

struct TieredPanel {
    w: usize,
    fb: Vec<Rgb565>,
    in_flight: Option<(IRect, Vec<Rgb565>)>,
}

impl TieredPanel {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            fb: vec![Rgb565::BLACK; w * h],
            in_flight: None,
        }
    }
}

impl DisplaySink<Rgb565> for TieredPanel {
    type Error = ();

    fn flush(&mut self, rect: IRect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
        let rw = rect.width() as usize;
        for row in 0..(rect.height() as usize) {
            let dst = ((rect.y0 as usize) + row) * self.w + (rect.x0 as usize);
            let src = row * rw;
            self.fb[dst..dst + rw].copy_from_slice(&pixels[src..src + rw]);
        }
        Ok(())
    }
}

impl AsyncDisplaySink<Rgb565> for TieredPanel {
    type Error = ();

    fn start_dma(&mut self, rect: IRect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
        assert!(self.in_flight.is_none(), "DMA overlap violation");
        self.in_flight = Some((rect, pixels.to_vec()));
        Ok(())
    }

    fn wait_dma_idle(&mut self) -> Result<(), Self::Error> {
        if let Some((rect, data)) = self.in_flight.take() {
            self.flush(rect, &data)?;
        }
        Ok(())
    }
}

struct OledPanel {
    w: usize,
    pages: Vec<u8>,
}

impl OledPanel {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            pages: vec![0; (h / 8) * w],
        }
    }
}

impl MonoPageSink for OledPanel {
    type Error = ();

    fn flush_page(&mut self, page: u8, x0: i32, bytes: &[u8]) -> Result<(), Self::Error> {
        let base = (page as usize) * self.w + (x0 as usize);
        self.pages[base..base + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
}

/// Unmodified upper-level UI view shared identically across Profile A and Profile B.
fn draw_dashboard<C: Canvas>(canvas: &mut C, screen: IRect, progress: u32) -> IRect {
    let mut bar_rect = IRect::EMPTY;
    let mut ui =
        Ui::new(canvas, screen, Theme::DARK, Input::default()).with_font(&FONT_CJK_15_4BPP);
    ui.col(Style::column().p(8).gap(6).bg(Theme::DARK.bg), |ui| {
        ui.text_sized("嵌入式前端", &FONT_CJK_15_4BPP, Theme::DARK.text);
        ui.row(Style::row().gap(6).h(20), |ui| {
            ui.badge("零堆内存", Tone::Success);
            ui.badge("硬件加速", Tone::Info);
        });
        bar_rect = ui.bar(260, 14, progress).rect;
    });
    bar_rect
}

/// Generic static-dispatch render helper — zero vtables, zero heap allocation.
fn render_with_tier<B, const N: usize>(
    backend: &mut B,
    damage: &DamageList<N>,
    screen: IRect,
    progress: u32,
) -> Result<(TierFrameStats, IRect), B::Error>
where
    B: RenderBackend<Rgb565>,
{
    let mut bar_rect = IRect::EMPTY;
    let stats = backend.render_damage(damage, Theme::DARK.bg, |canvas| {
        bar_rect = draw_dashboard(canvas, screen, progress);
    })?;
    Ok((stats, bar_rect))
}

#[test]
fn profile_a_and_profile_b_produce_identical_pixels_and_damage_counts() {
    let screen = IRect::new(0, 0, 284, 240);

    // Profile A: low-RAM software strip backend (8-row strip = 4544 bytes)
    let profile_a = RenderProfile::low_ram(8192);
    let mut strip_a = [Rgb565::BLACK; 284 * 8];
    let mut panel_a = TieredPanel::new(284, 240);
    let mut backend_a = LowRamStripBackend::new(profile_a, &mut strip_a, &mut panel_a).unwrap();

    // Profile B: 2.5D Chrom-ART blitter + PSRAM + ping-pong async DMA
    let profile_b = RenderProfile::accel_psram(16 * 1024, 2 * 1024 * 1024);
    let mut buf_b0 = [Rgb565::BLACK; 284 * 8];
    let mut buf_b1 = [Rgb565::BLACK; 284 * 8];
    let mut dma2d = ChromArt2dSim::new(16);
    let mut panel_b = TieredPanel::new(284, 240);
    let mut backend_b =
        AccelDmaBackend::new(profile_b, &mut buf_b0, &mut buf_b1, &mut dma2d, &mut panel_b)
            .unwrap();

    // 1. Full initial paint
    let mut damage = DamageList::<8>::with_bounds(screen);
    damage.push(screen);

    let (stats_a, bar_a) = render_with_tier(&mut backend_a, &damage, screen, 40).unwrap();
    let (stats_b, bar_b) = render_with_tier(&mut backend_b, &damage, screen, 40).unwrap();

    assert_eq!(bar_a, bar_b);
    assert_eq!(stats_a.tier, RenderTier::LowRamSoftware);
    assert_eq!(stats_b.tier, RenderTier::AccelDmaPsram);
    assert_eq!(stats_a.damage_rects, 1);
    assert_eq!(stats_b.damage_rects, 1);
    assert_eq!(stats_a.frame, stats_b.frame);
    assert_eq!(stats_a.dma_overlapped_strips, 0);
    assert_eq!(stats_b.dma_overlapped_strips, 29);
    assert_eq!(stats_a.accel.hw_fills, 0);
    assert!(stats_b.accel.hw_fills > 0);
    assert!(stats_b.accel.hw_alpha_blends > 0);
    assert_eq!(
        backend_a.sink().fb,
        backend_b.sink().fb,
        "Profile A and Profile B must produce identical pixels on full paint"
    );

    // 2. Idle frame: zero flushes and zero bytes on both tiers
    damage.clear();
    let (idle_a, _) = render_with_tier(&mut backend_a, &damage, screen, 40).unwrap();
    let (idle_b, _) = render_with_tier(&mut backend_b, &damage, screen, 40).unwrap();
    assert_eq!(idle_a.damage_rects, 0);
    assert_eq!(idle_b.damage_rects, 0);
    assert_eq!(idle_a.frame.flushes, 0);
    assert_eq!(idle_b.frame.flushes, 0);
    assert_eq!(idle_a.frame.bytes, 0);
    assert_eq!(idle_b.frame.bytes, 0);

    // 3. Incremental DamageList updates across progress steps
    let mut prev = 40u32;
    for next in [41, 120, 250, 80] {
        damage.clear();
        if let Some(d) = bar_a.bar_damage(prev, next) {
            damage.push(d);
        }
        let (inc_a, _) = render_with_tier(&mut backend_a, &damage, screen, next).unwrap();
        let (inc_b, _) = render_with_tier(&mut backend_b, &damage, screen, next).unwrap();

        assert_eq!(inc_a.damage_rects, inc_b.damage_rects);
        assert_eq!(inc_a.frame, inc_b.frame);
        assert_eq!(
            backend_a.sink().fb,
            backend_b.sink().fb,
            "Profile A and Profile B diverged on incremental update {prev} -> {next}"
        );
        prev = next;
    }
}

#[test]
fn profile_a_mono_page_backend_matches_full_redraw() {
    let screen = IRect::new(0, 0, 128, 64);
    let mut page_buf = [0u8; 128];
    let mut panel = OledPanel::new(128, 64);
    let mut backend =
        LowRamMonoPageBackend::new(PROFILE_A_OLED, 64, &mut page_buf, &mut panel).unwrap();

    let mut damage = DamageList::<4>::with_bounds(screen);
    damage.push(screen);
    let stats = backend
        .render_damage(&damage, Color::BLACK, |canvas| {
            let mut ui = Ui::new(canvas, screen, Theme::MONO, Input::default());
            ui.col(Style::column().p(4).gap(4), |ui| {
                ui.label("OLED Tier A");
                ui.bar(112, 10, 64);
            });
        })
        .unwrap();

    assert_eq!(stats.tier, RenderTier::LowRamSoftware);
    assert_eq!(stats.frame.bytes, 1024);
    assert_eq!(stats.buffer_bytes_used, 128);
    assert!(panel.pages.iter().any(|&b| b != 0));
}

#[test]
fn static_buffer_budget_rejects_overflow_and_profile_mismatch() {
    let mut small_buf = [Rgb565::BLACK; 284 * 4]; // 2272 bytes
    let mut panel = TieredPanel::new(284, 240);

    // Exceeds 1024-byte SRAM budget
    let err = LowRamStripBackend::with_budget(1024, &mut small_buf, &mut panel)
        .err()
        .unwrap();
    assert_eq!(
        err,
        BudgetError::ExceedsSramBudget {
            required: 2272,
            limit: 1024
        }
    );

    // Zero-length buffer rejected
    let mut empty: [Rgb565; 0] = [];
    assert_eq!(
        LowRamStripBackend::with_budget(1024, &mut empty, &mut panel).err(),
        Some(BudgetError::ZeroBuffer)
    );

    // Profile mismatch rejected
    assert_eq!(
        LowRamStripBackend::new(PROFILE_B_PSRAM, &mut small_buf, &mut panel).err(),
        Some(BudgetError::InvalidProfile)
    );

    let mut buf_a = [Rgb565::BLACK; 284 * 4];
    let mut buf_b = [Rgb565::BLACK; 284 * 4];
    let mut dma2d = ChromArt2dSim::new(16);
    assert_eq!(
        AccelDmaBackend::new(
            PROFILE_A_STRIP,
            &mut buf_a,
            &mut buf_b,
            &mut dma2d,
            &mut panel
        )
        .err(),
        Some(BudgetError::InvalidProfile)
    );

    // Total budget exceeded on Profile B
    let tight_b = RenderProfile::accel_psram(2048, 2048); // total 4096 < 4544
    assert_eq!(
        AccelDmaBackend::new(tight_b, &mut buf_a, &mut buf_b, &mut dma2d, &mut panel).err(),
        Some(BudgetError::ExceedsTotalBudget {
            required: 4544,
            limit: 4096
        })
    );
}
