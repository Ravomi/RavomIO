use super::*;

impl<'a, C: Canvas + ?Sized> Ui<'a, C> {
    /// Compact 8-phase animated activity indicator (matches `cpui::Spinner`).
    pub fn spinner(&mut self, phase: u32) -> IRect {
        let rect = self.alloc_rect(11, 11);
        const DOTS: [(i32, i32); 8] = [
            (4, 1),
            (7, 2),
            (8, 5),
            (7, 8),
            (4, 9),
            (1, 8),
            (0, 5),
            (1, 2),
        ];
        let head = (phase % 8) as usize;
        for (i, &(dx, dy)) in DOTS.iter().enumerate() {
            let active = i == head || (i + 1) % 8 == head || (i + 2) % 8 == head;
            let c = if active {
                self.theme.accent
            } else {
                self.theme.border
            };
            let sz = if i == head { 2 } else { 1 };
            self.canvas
                .fill_rect(IRect::new(rect.x0 + dx, rect.y0 + dy, sz, sz), c);
        }
        rect
    }

    /// Animated 240° circular arc dial gauge (`0..=100%`) with spring-eased needle and digital readout.
    pub fn gauge(&mut self, size: i32, percent: u8, label: &str) -> IRect {
        let key = self.next_widget_key(b"gauge");
        let sz = size.max(24);
        let rect = self.alloc_rect(sz, sz);
        if rect.intersect(self.canvas.clip_rect()).is_empty() {
            return rect;
        }

        let pct = percent.min(100) as f32;
        let shown_pct = match self.anim.as_deref_mut() {
            Some(a) => a
                .step_length(key, 0, pct, Motion::SPRING, Some(rect))
                .clamp(0.0, 105.0),
            None => pct,
        };

        let cx = rect.x0 as f32 + (sz as f32) * 0.5;
        let cy = rect.y0 as f32 + (sz as f32) * 0.52;
        let r = (sz as f32) * 0.42;

        // Track arc (150° .. 390° = 240° sweep)
        draw_gauge_arc(
            self.canvas,
            rect,
            (cx, cy),
            r,
            150.0,
            390.0,
            self.theme.border,
        );
        let active_end = 150.0 + 240.0 * (shown_pct / 100.0).clamp(0.0, 1.0);
        if active_end > 151.0 {
            draw_gauge_arc(
                self.canvas,
                rect,
                (cx, cy),
                r - 1.0,
                150.0,
                active_end,
                self.theme.bar_fg,
            );
        }

        // Needle from center toward `active_end`
        let rad = active_end * (PI / 180.0);
        let nx = cx + (r - 3.0) * libm::cosf(rad);
        let ny = cy + (r - 3.0) * libm::sinf(rad);
        draw_gauge_line(self.canvas, rect, (cx, cy), (nx, ny), self.theme.accent);
        self.canvas.fill_rect(
            IRect::new(cx as i32 - 1, cy as i32 - 1, 3, 3),
            self.theme.text,
        );

        if !label.is_empty() {
            let (tw, th) = self.font.measure_line(label);
            let tx = rect.x0 + (sz - tw) / 2;
            let ty = (rect.y1 - th - 1).max(rect.y0);
            draw_text_line(self.font, self.canvas, tx, ty, label, self.theme.text, None);
        }
        rect
    }

    /// Horizontal step progress indicator (`[1]--[2]--[3]`, matches `cpui::Steps`).
    pub fn steps(&mut self, labels: &[&str], current: usize, width: i32) -> IRect {
        let key = self.next_widget_key(b"steps");
        let rect = self.alloc_rect(width, 11);
        if labels.is_empty() {
            return rect;
        }
        let anim_cur = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key, 0, current as f32, Motion::REVEAL, Some(rect)),
            None => current as f32,
        };
        let n = labels.len() as i32;
        let slot_w = width / n;
        for (i, &lbl) in labels.iter().enumerate() {
            let x0 = rect.x0 + (i as i32) * slot_w;
            let lit = ((anim_cur + 1.0) - (i as f32)).clamp(0.0, 1.0);
            let (bg, fg) = if self.theme.is_mono() {
                if i <= current {
                    (self.theme.accent, self.theme.accent_text)
                } else {
                    (self.theme.surface, self.theme.muted_text)
                }
            } else {
                (
                    self.theme.surface.lerp(self.theme.accent, lit),
                    self.theme.muted_text.lerp(self.theme.accent_text, lit),
                )
            };
            let pill_w = (slot_w - 3).max(8);
            let pill_h = (self.font.line_height() + 4).max(11);
            let pill = IRect::new(x0, rect.y0, pill_w, pill_h);
            self.canvas.fill_rect(pill, bg);
            self.canvas.stroke_rect(pill, 1, self.theme.border);
            let (tw, th) = self.font.measure_line(lbl);
            let tx = pill.x0 + (pill.width() - tw).max(0) / 2;
            let ty = pill.y0 + (pill.height() - th) / 2;
            draw_text_line(self.font, self.canvas, tx, ty, lbl, fg, None);
        }
        rect
    }

    /// Compact data table with header and row dividers (matches `cpui::Table`).
    pub fn table<const COLS: usize>(
        &mut self,
        headers: &[&str; COLS],
        rows: &[[&str; COLS]],
        width: i32,
        row_height: i32,
    ) -> IRect {
        let total_rows = 1 + rows.len() as i32;
        let h = total_rows * row_height + 1;
        let rect = self.alloc_rect(width, h);
        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let col_w = (width - 2) / (COLS.max(1) as i32);
        let max_cell_px = (col_w - 5).max(0);
        let fh = self.font.line_height();
        let hdr_rect = IRect::new(rect.x0 + 1, rect.y0 + 1, width - 2, row_height - 1);
        self.canvas.fill_rect(hdr_rect, self.theme.bg);
        for (c, &h_txt) in headers.iter().enumerate() {
            let cx = rect.x0 + 3 + (c as i32) * col_w;
            let cy = hdr_rect.y0 + (hdr_rect.height() - fh).max(0) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                cx,
                cy,
                clip_text_px(self.font, h_txt, max_cell_px),
                self.theme.muted_text,
                None,
            );
        }
        self.canvas.draw_hline(
            rect.x0 + 1,
            rect.y0 + row_height,
            width - 2,
            self.theme.border,
        );

        let clip = self.canvas.clip_rect();
        for (r_idx, row) in rows.iter().enumerate() {
            let ry = rect.y0 + 1 + ((r_idx as i32) + 1) * row_height;
            let r_rect = IRect::new(rect.x0 + 1, ry, width - 2, row_height - 1);
            if !r_rect.intersect(clip).is_empty() {
                for (c, &cell) in row.iter().enumerate() {
                    let cx = rect.x0 + 3 + (c as i32) * col_w;
                    let cy = r_rect.y0 + (r_rect.height() - fh).max(0) / 2;
                    draw_text_line(
                        self.font,
                        self.canvas,
                        cx,
                        cy,
                        clip_text_px(self.font, cell, max_cell_px),
                        self.theme.text,
                        None,
                    );
                }
            }
        }
        rect
    }

    /// Custom immediate-mode drawing area (waveforms, gauges, charts; matches `cpui::Ui::canvas`).
    pub fn canvas_area(
        &mut self,
        width: i32,
        height: i32,
        paint: impl FnOnce(&mut C, IRect, Theme),
    ) -> IRect {
        let rect = self.alloc_rect(width, height);
        if !rect.intersect(self.canvas.clip_rect()).is_empty() {
            paint(self.canvas, rect, self.theme);
        }
        rect
    }

    /// Virtualized scrollable list with automatic smooth pixel-gliding scroll & selection bar
    /// when [`crate::Animator`] is attached, plus automatic right-edge scrollbar thumb!
    pub fn list(
        &mut self,
        items: &[&str],
        scroll_offset: usize,
        selected: usize,
        visible_rows: usize,
        item_height: i32,
        width: Option<i32>,
    ) -> (Response, Option<usize>) {
        let key = self.next_widget_key(b"list");
        let avail = self.available_rect();
        let w = width.unwrap_or_else(|| avail.width());
        let h = (visible_rows as i32) * item_height;
        let rect = self.alloc_rect(w, h);

        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);

        let item_h = item_height.max(1);
        let target_scroll_px = (scroll_offset as i32) * item_h;
        let target_sel_px = (selected as i32) * item_h;

        let (scroll_px, sel_px) = match self.anim.as_deref_mut() {
            Some(a) => {
                let sp = a.step_length(key, 0, target_scroll_px as f32, Motion::GLIDE, Some(rect));
                let sl = a.step_length(key, 1, target_sel_px as f32, Motion::DEFAULT, Some(rect));
                ((sp + 0.5) as i32, (sl + 0.5) as i32)
            }
            None => (target_scroll_px, target_sel_px),
        };

        let inner = IRect {
            x0: rect.x0 + 1,
            y0: rect.y0 + 1,
            x1: (rect.x1 - 1).max(rect.x0 + 1),
            y1: (rect.y1 - 1).max(rect.y0 + 1),
        };
        let has_scrollbar = items.len() > visible_rows && inner.width() > 16;
        let content_w = if has_scrollbar {
            inner.width() - 3
        } else {
            inner.width()
        };

        let mut clicked_item = None;
        let first_idx = (scroll_px / item_h).max(0) as usize;
        let last_idx = ((scroll_px + inner.height() + item_h - 1) / item_h)
            .max(0)
            .min(items.len() as i32) as usize;

        let mut clipped = ClippedCanvas::new(self.canvas, inner);

        // Draw gliding selection highlight bar inside clipped viewport
        if !items.is_empty() {
            let sel_bar = IRect::new(
                inner.x0,
                inner.y0 + sel_px - scroll_px,
                content_w,
                item_h - 1,
            );
            clipped.fill_rect(sel_bar, self.theme.accent);

            for (idx, &raw_item) in items.iter().enumerate().take(last_idx).skip(first_idx) {
                let row_y = inner.y0 + (idx as i32) * item_h - scroll_px;
                let row_rect = IRect::new(inner.x0, row_y, content_w, item_h - 1);
                let hit_rect = row_rect.intersect(inner);
                if self.input.pointer_clicked
                    && !hit_rect.is_empty()
                    && self
                        .input
                        .pointer
                        .is_some_and(|(px, py)| hit_rect.contains(px, py))
                {
                    clicked_item = Some(idx);
                }
                if row_rect.intersect(clipped.clip_rect()).is_empty() {
                    continue;
                }
                let mid_y = row_y + (item_h - 1) / 2;
                let over_sel = mid_y >= sel_bar.y0 && mid_y < sel_bar.y1;
                let fg = if over_sel {
                    self.theme.accent_text
                } else {
                    self.theme.text
                };
                let ty = row_rect.y0 + (row_rect.height() - self.font.line_height()).max(0) / 2;
                let max_text_w = (row_rect.width() - 6).max(0);
                let clipped_item = clip_text_px(self.font, raw_item, max_text_w);
                draw_text_line(
                    self.font,
                    &mut clipped,
                    row_rect.x0 + 3,
                    ty,
                    clipped_item,
                    fg,
                    None,
                );
            }
        }

        if has_scrollbar {
            let total_px = ((items.len() as i32) * item_h).max(1);
            let track_h = inner.height().max(4);
            let thumb_h = ((track_h * track_h) / total_px).clamp(4, track_h);
            let max_scroll = (total_px - track_h).max(1);
            let thumb_y =
                inner.y0 + ((scroll_px.clamp(0, max_scroll) * (track_h - thumb_h)) / max_scroll);
            self.canvas.fill_rect(
                IRect::new(inner.x1 - 2, thumb_y, 2, thumb_h),
                self.theme.border,
            );
        }

        (
            Response {
                rect,
                clicked: clicked_item.is_some(),
                changed: clicked_item.is_some(),
                focused: false,
                hovered: false,
            },
            clicked_item,
        )
    }

    /// Floating notification toast overlay that smoothly slides in from the bottom edge of `screen`
    /// (`Motion::SPRING`) while `open == true` and slides back out when dismissed (matches `cpui::Toasts`).
    pub fn toast(&mut self, open: bool, tone: Tone, title: &str, screen: IRect) -> IRect {
        let key = self.next_widget_key(b"toast");
        let fh = self.font.line_height();
        let h = (fh + 6).max(14);
        let margin_x = if screen.width() <= 132 { 3 } else { 12 };
        let w = (screen.width() - margin_x * 2).clamp(48, 220);
        let x0 = screen.x0 + (screen.width() - w) / 2;
        let rest_y = screen.y1 - h - 2;
        let full_travel_rect = IRect::new(x0, rest_y - 3, w, h + 6);

        let shown = match self.anim.as_deref_mut() {
            Some(a) => a.fade(key, 0, open, Motion::SPRING, Some(full_travel_rect)),
            None => {
                if open {
                    1.0
                } else {
                    0.0
                }
            }
        };
        if !open && shown <= 0.01 {
            return IRect::EMPTY;
        }

        let slide_off = (((h + 3) as f32) * (1.0 - shown) + 0.5) as i32;
        let rect = IRect::new(x0, rest_y + slide_off, w, h);
        let (bg, fg, border) = self.theme.tone_colors(tone);
        self.paint_box(rect, Some(bg), Some(border), 1);
        self.canvas
            .fill_rect(IRect::new(rect.x0, rect.y0, 3, rect.height()), border);

        let icon_shapes = match tone {
            Tone::Success => IconName::Check.shapes(),
            Tone::Warning => IconName::Warning.shapes(),
            Tone::Danger => IconName::Error.shapes(),
            Tone::Info | Tone::Neutral => IconName::Bell.shapes(),
        };
        draw_shapes_rotated(
            self.canvas,
            &icon_shapes,
            rect.x0 + 5,
            rect.y0 + (h - 8) / 2,
            8,
            0.0,
            fg,
        );

        let max_w = (rect.width() - 18).max(0);
        let clipped_txt = clip_text_px(self.font, title, max_w);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 16,
            rect.y0 + (h - fh).max(0) / 2,
            clipped_txt,
            fg,
            None,
        );
        rect
    }

    /// Centered modal confirmation dialog overlay with animated pop-in reveal and `[NO]` / `[OK]` actions (matches `cpui::Ui::dialog`).
    pub fn dialog(
        &mut self,
        open: &mut bool,
        title: &str,
        message: &str,
        screen: IRect,
    ) -> DialogAction {
        let key = self.next_widget_key(b"dlg");
        let w = (screen.width() - 12).clamp(80, 210);
        let h = if screen.height() <= 68 { 46 } else { 62 };
        let x0 = screen.x0 + (screen.width() - w) / 2;
        let rest_y = screen.y0 + (screen.height() - h) / 2;
        let dirty_zone = IRect::new(x0 - 2, rest_y - 2, w + 4, h + 10);

        let shown = match self.anim.as_deref_mut() {
            Some(a) => a.fade(key, 0, *open, Motion::REVEAL, Some(dirty_zone)),
            None => {
                if *open {
                    1.0
                } else {
                    0.0
                }
            }
        };
        if !*open && shown <= 0.01 {
            return DialogAction::None;
        }

        let dy = (6.0 * (1.0 - shown) + 0.5) as i32;
        let rect = IRect::new(x0, rest_y + dy, w, h);

        // Drop shadow + modal card frame
        self.canvas.fill_rect(
            IRect::new(rect.x0 + 2, rect.y0 + 2, rect.width(), rect.height()),
            self.theme.bg,
        );
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.accent), 1);

        let fh = self.font.line_height();
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + 3,
            title,
            self.theme.text,
            None,
        );
        self.canvas.draw_hline(
            rect.x0 + 3,
            rect.y0 + fh + 5,
            rect.width() - 6,
            self.theme.border,
        );
        draw_text_wrapped(
            self.font,
            self.canvas,
            rect.x0 + 5,
            rect.y0 + fh + 8,
            (rect.width() - 10).max(16),
            message,
            self.theme.muted_text,
        );

        let mut action = DialogAction::None;
        let btn_h = (fh + 4).max(11);
        let btn_y = rect.y1 - btn_h - 3;
        let btn_w = (self.font.measure_line("确认").0 + 10).max(30);
        let cancel_r = IRect::new(rect.x1 - btn_w * 2 - 8, btn_y, btn_w, btn_h);
        let ok_r = IRect::new(rect.x1 - btn_w - 4, btn_y, btn_w, btn_h);

        if *open {
            let (c_foc, c_hov, c_clk) = self.next_focus_hit(cancel_r);
            let (o_foc, o_hov, o_clk) = self.next_focus_hit(ok_r);

            for (r, hot, primary, txt) in [
                (cancel_r, c_foc || c_hov, false, "NO"),
                (ok_r, o_foc || o_hov, true, "OK"),
            ] {
                let (bg, fg) = if hot || primary {
                    (self.theme.accent, self.theme.accent_text)
                } else {
                    (self.theme.bg, self.theme.text)
                };
                self.paint_box(r, Some(bg), Some(self.theme.border), 1);
                let (tw, th) = self.font.measure_line(txt);
                draw_text_line(
                    self.font,
                    self.canvas,
                    r.x0 + (r.width() - tw) / 2,
                    r.y0 + (r.height() - th) / 2,
                    txt,
                    fg,
                    None,
                );
            }

            if c_clk {
                *open = false;
                action = DialogAction::Cancelled;
            } else if o_clk {
                *open = false;
                action = DialogAction::Confirmed;
            }
        }
        action
    }
}

fn draw_gauge_line<C: Canvas + ?Sized>(
    canvas: &mut C,
    bounds: IRect,
    p0: (f32, f32),
    p1: (f32, f32),
    color: Color,
) {
    let shape = Shape::Line { from: p0, to: p1 };
    if let Shape::Line { from, to } = shape {
        let mut x0 = (from.0 + 0.5) as i32;
        let mut y0 = (from.1 + 0.5) as i32;
        let x1 = (to.0 + 0.5) as i32;
        let y1 = (to.1 + 0.5) as i32;
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let clip = bounds.intersect(canvas.clip_rect());
        loop {
            if clip.contains(x0, y0) {
                canvas.set_pixel(x0, y0, color);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

fn draw_gauge_arc<C: Canvas + ?Sized>(
    canvas: &mut C,
    bounds: IRect,
    center: (f32, f32),
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    color: Color,
) {
    let steps = (((end_deg - start_deg).abs() * 0.16) as i32).clamp(8, 32);
    let step_rad = ((end_deg - start_deg) / (steps as f32)) * (PI / 180.0);
    let start_rad = start_deg * (PI / 180.0);
    let mut vx = radius * libm::cosf(start_rad);
    let mut vy = radius * libm::sinf(start_rad);
    let cos_s = libm::cosf(step_rad);
    let sin_s = libm::sinf(step_rad);

    let mut prev = (center.0 + vx, center.1 + vy);
    for _ in 0..steps {
        let nx = vx * cos_s - vy * sin_s;
        let ny = vx * sin_s + vy * cos_s;
        vx = nx;
        vy = ny;
        let cur = (center.0 + vx, center.1 + vy);
        draw_gauge_line(canvas, bounds, prev, cur, color);
        prev = cur;
    }
}

fn clip_text_px<'a>(font: &dyn TextFont, s: &'a str, max_px: i32) -> &'a str {
    if max_px <= 0 {
        return "";
    }
    let mut w = 0i32;
    for (byte_idx, ch) in s.char_indices() {
        let adv = font.char_advance(ch);
        if w + adv > max_px {
            return &s[..byte_idx];
        }
        w += adv;
    }
    s
}
