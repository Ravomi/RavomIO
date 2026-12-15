use super::*;

impl<'a, C: Canvas + ?Sized> Ui<'a, C> {
    /// Interactive button returning inline [`Response`] (`clicked()`, `focused()`).
    pub fn button(&mut self, text: &str, style: Style) -> Response {
        self.button_variant(text, ButtonVariant::Secondary, style)
    }

    /// Interactive button with semantic [`ButtonVariant`] (`Primary`, `Secondary`, `Outline`, `Ghost`, `Danger`).
    pub fn button_variant(&mut self, text: &str, variant: ButtonVariant, style: Style) -> Response {
        let key = self.next_widget_key(b"btn");
        let (tw, th) = self.font.measure_line(text);
        let pad_x = if style.pad_x == 0 { 4 } else { style.pad_x };
        let pad_y = if style.pad_y == 0 { 2 } else { style.pad_y };
        let w = style.width.unwrap_or(tw + pad_x * 2);
        let h = style.height.unwrap_or(th + pad_y * 2);
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let hot = focused || hovered;
        let hot_t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if hot { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if hot {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (base_bg, base_fg, base_bd) = match variant {
            ButtonVariant::Primary => (
                Some(self.theme.accent),
                self.theme.accent_text,
                Some(self.theme.accent),
            ),
            ButtonVariant::Secondary => (
                Some(style.bg.unwrap_or(self.theme.surface)),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Outline => (
                Some(self.theme.bg),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Ghost => (None, style.fg.unwrap_or(self.theme.text), None),
            ButtonVariant::Danger => (
                Some(self.theme.danger),
                Color::WHITE,
                Some(self.theme.danger),
            ),
        };

        let (bg, fg, border) = if self.theme.is_mono() {
            if hot {
                (
                    Some(self.theme.accent),
                    self.theme.accent_text,
                    Some(self.theme.border),
                )
            } else {
                (base_bg, base_fg, base_bd)
            }
        } else if hot_t > 0.01 {
            let from_bg = base_bg.unwrap_or(self.theme.bg);
            (
                Some(from_bg.lerp(self.theme.accent, hot_t)),
                base_fg.lerp(self.theme.accent_text, hot_t),
                Some(
                    base_bd
                        .unwrap_or(self.theme.border)
                        .lerp(self.theme.border, hot_t),
                ),
            )
        } else {
            (base_bg, base_fg, base_bd)
        };

        self.paint_box(rect, bg, border, style.rounded);

        let text_x = rect.x0 + (rect.width() - tw) / 2;
        let text_y = rect.y0 + (rect.height() - th) / 2;
        draw_text_line(self.font, self.canvas, text_x, text_y, text, fg, None);

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Button with leading [`IconName`] vector icon and optional text label (matches `cpui::Button::icon`).
    #[inline]
    pub fn icon_button(
        &mut self,
        icon: IconName,
        text: &str,
        variant: ButtonVariant,
        style: Style,
    ) -> Response {
        self.icon_shapes_button(&icon.shapes(), text, variant, style)
    }

    fn icon_shapes_button(
        &mut self,
        icon_shapes: &[Shape],
        text: &str,
        variant: ButtonVariant,
        style: Style,
    ) -> Response {
        let key = self.next_widget_key(b"ibtn");
        let (tw, th) = self.font.measure_line(text);
        let icon_sz = if style.height.unwrap_or(13) >= 18 {
            12
        } else {
            9
        };
        let inner_gap = if text.is_empty() { 0 } else { 3 };
        let pad_x = if style.pad_x == 0 { 3 } else { style.pad_x };
        let pad_y = if style.pad_y == 0 { 2 } else { style.pad_y };
        let content_w = icon_sz + inner_gap + tw;
        let w = style.width.unwrap_or(content_w + pad_x * 2);
        let h = style.height.unwrap_or(icon_sz.max(th) + pad_y * 2);
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let hot = focused || hovered;
        let hot_t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if hot { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if hot {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (base_bg, base_fg, base_bd) = match variant {
            ButtonVariant::Primary => (
                Some(self.theme.accent),
                self.theme.accent_text,
                Some(self.theme.accent),
            ),
            ButtonVariant::Secondary => (
                Some(style.bg.unwrap_or(self.theme.surface)),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Outline => (
                Some(self.theme.bg),
                style.fg.unwrap_or(self.theme.text),
                Some(style.border.unwrap_or(self.theme.border)),
            ),
            ButtonVariant::Ghost => (None, style.fg.unwrap_or(self.theme.text), None),
            ButtonVariant::Danger => (
                Some(self.theme.danger),
                Color::WHITE,
                Some(self.theme.danger),
            ),
        };

        let (bg, fg, border) = if self.theme.is_mono() {
            if hot {
                (
                    Some(self.theme.accent),
                    self.theme.accent_text,
                    Some(self.theme.border),
                )
            } else {
                (base_bg, base_fg, base_bd)
            }
        } else if hot_t > 0.01 {
            (
                Some(
                    base_bg
                        .unwrap_or(self.theme.bg)
                        .lerp(self.theme.accent, hot_t),
                ),
                base_fg.lerp(self.theme.accent_text, hot_t),
                Some(
                    base_bd
                        .unwrap_or(self.theme.border)
                        .lerp(self.theme.border, hot_t),
                ),
            )
        } else {
            (base_bg, base_fg, base_bd)
        };

        self.paint_box(rect, bg, border, style.rounded);
        let start_x = rect.x0 + (rect.width() - content_w).max(0) / 2;
        let icon_y = rect.y0 + (rect.height() - icon_sz) / 2;
        draw_shapes_rotated(self.canvas, icon_shapes, start_x, icon_y, icon_sz, 0.0, fg);
        if !text.is_empty() {
            let text_y = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                start_x + icon_sz + inner_gap,
                text_y,
                text,
                fg,
                None,
            );
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Stateful press-toggle button (matches `cpui::Toggle`).
    pub fn toggle(&mut self, text: &str, active: &mut bool, style: Style) -> Response {
        let variant = if *active {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Outline
        };
        let mut resp = self.button_variant(text, variant, style);
        if resp.clicked {
            *active = !*active;
            resp.changed = true;
        } else {
            resp.changed = false;
        }
        resp
    }

    /// Pill toggle switch (`[  |##]` -> `[##|  ]`) with smooth sliding knob & color transition (matches `cpui::Switch`).
    pub fn switch(&mut self, label: &str, on: &mut bool) -> Response {
        let key = self.next_widget_key(b"switch");
        let (tw, th) = self.font.measure_line(label);
        let sw_w = 18;
        let sw_h = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let rect = self.alloc_rect(sw_w + gap + tw + 4, sw_h.max(th) + 2);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked {
            *on = !*on;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *on { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *on {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (row_bg, row_fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, row_bg);

        let track_y = rect.y0 + (rect.height() - sw_h) / 2;
        let track = IRect::new(rect.x0 + 2, track_y, sw_w, sw_h);
        let track_fill = if focused || hovered || self.theme.is_mono() {
            self.theme.surface
        } else {
            self.theme.surface.lerp(self.theme.bar_fg, t)
        };
        self.canvas.fill_rect(track, track_fill);
        self.canvas.stroke_rect(track, 1, row_fg);

        let travel = (sw_w - 9) as f32; // track.x0 + 2 .. track.x1 - 7
        let knob_x = track.x0 + 2 + (travel * t + 0.5) as i32;
        let knob_color = if !self.theme.is_mono() && t > 0.5 && !(focused || hovered) {
            Color::WHITE
        } else {
            row_fg
        };
        self.canvas
            .fill_rect(IRect::new(knob_x, track.y0 + 2, 5, sw_h - 4), knob_color);

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                track.x1 + gap,
                ty,
                label,
                row_fg,
                None,
            );
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Interactive boolean checkbox (`[x] Label` / `[ ] Label`) with animated center check growth (matches `cpui::Checkbox`).
    pub fn checkbox(&mut self, label: &str, checked: &mut bool) -> Response {
        let key = self.next_widget_key(b"chk");
        let (tw, th) = self.font.measure_line(label);
        let box_size = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let w = box_size + gap + tw + 4;
        let h = box_size.max(th) + 2;
        let rect = self.alloc_rect(w, h);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked {
            *checked = !*checked;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *checked { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *checked {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let box_y = rect.y0 + (rect.height() - box_size) / 2;
        let box_rect = IRect::new(rect.x0 + 2, box_y, box_size, box_size);
        self.canvas.stroke_rect(box_rect, 1, fg);
        let fill_sz = (((box_size - 4) as f32) * t + 0.5) as i32;
        if fill_sz > 0 {
            let offset = (box_size - fill_sz) / 2;
            self.canvas.fill_rect(
                IRect::new(box_rect.x0 + offset, box_rect.y0 + offset, fill_sz, fill_sz),
                fg,
            );
        }

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                box_rect.x1 + gap,
                ty,
                label,
                fg,
                None,
            );
        }

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Exclusive radio option (`(*) Label` / `( ) Label`) with animated center dot (matches `cpui::Radio`).
    pub fn radio<T: Copy + PartialEq>(
        &mut self,
        label: &str,
        current: &mut T,
        value: T,
    ) -> Response {
        let key = self.next_widget_key(b"radio");
        let (tw, th) = self.font.measure_line(label);
        let d = 9;
        let gap = if label.is_empty() { 0 } else { 4 };
        let rect = self.alloc_rect(d + gap + tw + 4, d.max(th) + 2);

        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        let mut changed = false;
        if clicked && *current != value {
            *current = value;
            changed = true;
        }

        let t = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *current == value { 1.0 } else { 0.0 },
                Motion::DEFAULT,
                Some(rect),
            ),
            None => {
                if *current == value {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let cy = rect.y0 + (rect.height() - d) / 2;
        let circle = IRect::new(rect.x0 + 2, cy, d, d);
        self.paint_box(circle, None, Some(fg), 1);
        let dot_sz = (3.0 * t + 0.5) as i32;
        if dot_sz > 0 {
            let off = (d - dot_sz) / 2;
            self.canvas.fill_rect(
                IRect::new(circle.x0 + off, circle.y0 + off, dot_sz, dot_sz),
                fg,
            );
        }

        if !label.is_empty() {
            let ty = rect.y0 + (rect.height() - th) / 2;
            draw_text_line(self.font, self.canvas, circle.x1 + gap, ty, label, fg, None);
        }

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Segmented control (`[ A | B | C ]`) with smooth gliding selection pill and per-glyph dynamic contrast (matches `cpui::Segmented`).
    pub fn segmented(
        &mut self,
        options: &[&str],
        selected: &mut usize,
        width: i32,
        height: i32,
    ) -> Response {
        let key = self.next_widget_key(b"seg");
        let count = options.len().max(1) as i32;
        let outer = self.alloc_rect(width, height);
        self.canvas.fill_rect(outer, self.theme.surface);
        self.canvas.stroke_rect(outer, 1, self.theme.border);

        let seg_w = (width - 2) / count;
        let mut any_clicked = false;
        let mut changed = false;
        let mut any_focused = false;
        let mut any_hovered = false;
        let mut focused_idx = None;
        let mut hovered_idx = None;

        for idx in 0..options.len() {
            let x0 = outer.x0 + 1 + (idx as i32) * seg_w;
            let x1 = if idx + 1 == options.len() {
                outer.x1 - 1
            } else {
                x0 + seg_w
            };
            let cell = IRect {
                x0,
                y0: outer.y0 + 1,
                x1,
                y1: outer.y1 - 1,
            };
            let (focused, hovered, clicked) = self.next_focus_hit(cell);
            any_focused |= focused;
            any_hovered |= hovered;
            if focused {
                focused_idx = Some(idx);
            }
            if hovered {
                hovered_idx = Some(idx);
            }
            if clicked {
                any_clicked = true;
                if *selected != idx {
                    *selected = idx;
                    changed = true;
                }
            }
        }

        let sel = (*selected).min(options.len().saturating_sub(1));
        let sel_x0 = outer.x0 + 1 + (sel as i32) * seg_w;
        let sel_x1 = if sel + 1 == options.len() {
            outer.x1 - 1
        } else {
            sel_x0 + seg_w
        };
        let target_x = sel_x0 as f32;
        let target_w = (sel_x1 - sel_x0) as f32;

        let (pill_x, pill_w) = match self.anim.as_deref_mut() {
            Some(a) => {
                let px = a.step_length(key, 0, target_x, Motion::REVEAL, Some(outer));
                let pw = a.step_length(key, 1, target_w, Motion::REVEAL, Some(outer));
                ((px + 0.5) as i32, (pw + 0.5) as i32)
            }
            None => (sel_x0, sel_x1 - sel_x0),
        };

        let pill = IRect::new(pill_x, outer.y0 + 1, pill_w, outer.height() - 2);
        if !outer.intersect(self.canvas.clip_rect()).is_empty() {
            self.canvas.fill_rect(pill, self.theme.accent);

            for (idx, &label) in options.iter().enumerate() {
                let x0 = outer.x0 + 1 + (idx as i32) * seg_w;
                let x1 = if idx + 1 == options.len() {
                    outer.x1 - 1
                } else {
                    x0 + seg_w
                };
                let cell = IRect {
                    x0,
                    y0: outer.y0 + 1,
                    x1,
                    y1: outer.y1 - 1,
                };
                let is_focus_or_hover = focused_idx == Some(idx) || hovered_idx == Some(idx);
                if is_focus_or_hover && sel != idx {
                    self.canvas.stroke_rect(cell, 1, self.theme.accent);
                }
                let (tw, th) = self.font.measure_line(label);
                let mut cx = cell.x0 + (cell.width() - tw) / 2;
                let ty = cell.y0 + (cell.height() - th) / 2;
                for ch in label.chars() {
                    let adv = self.font.char_advance(ch);
                    let mid_x = cx + adv / 2;
                    let over_pill = mid_x >= pill.x0 && mid_x < pill.x1;
                    let fg = if over_pill {
                        self.theme.accent_text
                    } else if is_focus_or_hover {
                        self.theme.text
                    } else {
                        self.theme.muted_text
                    };
                    let mut buf = [0u8; 4];
                    draw_text_line(
                        self.font,
                        self.canvas,
                        cx,
                        ty,
                        ch.encode_utf8(&mut buf),
                        fg,
                        None,
                    );
                    cx += adv;
                }
            }
        }

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: any_hovered,
        }
    }

    /// Top navigation tab bar with smoothly gliding active bottom indicator (matches `cpui::Tabs`).
    pub fn tabs(
        &mut self,
        titles: &[&str],
        selected: &mut usize,
        width: i32,
        height: i32,
    ) -> Response {
        let key = self.next_widget_key(b"tabs");
        let count = titles.len().max(1) as i32;
        let outer = self.alloc_rect(width, height);
        self.canvas
            .draw_hline(outer.x0, outer.y1 - 1, outer.width(), self.theme.border);

        let tab_w = width / count;
        let mut any_clicked = false;
        let mut changed = false;
        let mut any_focused = false;
        let mut any_hovered = false;

        let vis_tabs = !outer.intersect(self.canvas.clip_rect()).is_empty();
        for (idx, &title) in titles.iter().enumerate() {
            let x0 = outer.x0 + (idx as i32) * tab_w;
            let x1 = if idx + 1 == titles.len() {
                outer.x1
            } else {
                x0 + tab_w
            };
            let cell = IRect {
                x0,
                y0: outer.y0,
                x1,
                y1: outer.y1 - 1,
            };
            let (focused, hovered, clicked) = self.next_focus_hit(cell);
            any_focused |= focused;
            any_hovered |= hovered;
            if clicked {
                any_clicked = true;
                if *selected != idx {
                    *selected = idx;
                    changed = true;
                }
            }

            if vis_tabs {
                let is_sel = *selected == idx;
                let (bg, fg) = if focused || hovered {
                    (self.theme.accent, self.theme.accent_text)
                } else if is_sel {
                    (self.theme.surface, self.theme.text)
                } else {
                    (self.theme.bg, self.theme.muted_text)
                };
                self.canvas.fill_rect(cell, bg);
                let (tw, th) = self.font.measure_line(title);
                let tx = cell.x0 + (cell.width() - tw) / 2;
                let ty = cell.y0 + (cell.height() - th) / 2;
                draw_text_line(self.font, self.canvas, tx, ty, title, fg, None);
            }
        }

        // Gliding 2px bottom indicator bar (matches upstream `tabs::slide`!)
        let sel = (*selected).min(titles.len().saturating_sub(1));
        let sel_x0 = outer.x0 + (sel as i32) * tab_w;
        let sel_x1 = if sel + 1 == titles.len() {
            outer.x1
        } else {
            sel_x0 + tab_w
        };
        let (ind_x, ind_w) = match self.anim.as_deref_mut() {
            Some(a) => {
                let ix = a.step_length(key, 0, sel_x0 as f32, Motion::REVEAL, Some(outer));
                let iw = a.step_length(
                    key,
                    1,
                    (sel_x1 - sel_x0) as f32,
                    Motion::REVEAL,
                    Some(outer),
                );
                ((ix + 0.5) as i32, (iw + 0.5) as i32)
            }
            None => (sel_x0, sel_x1 - sel_x0),
        };
        self.canvas
            .fill_rect(IRect::new(ind_x, outer.y1 - 2, ind_w, 2), self.theme.accent);

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: any_hovered,
        }
    }

    /// Interactive horizontal slider with smooth thumb glide, supporting pointer drag/click,
    /// `Adjust` delta, and `Confirm` +10% cycling (matches `cpui::Slider`).
    pub fn slider(&mut self, width: i32, value: &mut i32, range: RangeInclusive<i32>) -> Response {
        let key = self.next_widget_key(b"slider");
        let min = *range.start();
        let max = (*range.end()).max(min + 1);
        let span = (max - min) as i64;
        *value = (*value).clamp(min, max);

        let h = 11;
        let rect = self.alloc_rect(width, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);

        let mut changed = false;
        let mut dragging = false;
        let track_x0 = rect.x0 + 3;
        let track_w = (rect.width() - 6).max(1);

        if (self.input.pointer_down || self.input.pointer_clicked)
            && let Some((px, py)) = self.input.pointer
            && rect.contains(px, py)
        {
            dragging = true;
            let rel = (px - track_x0).clamp(0, track_w) as i64;
            let new_val = min + ((rel * span + (track_w as i64 / 2)) / (track_w as i64)) as i32;
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if focused && self.adjust_delta != 0 {
            let new_val = (*value + self.adjust_delta).clamp(min, max);
            if new_val != *value {
                *value = new_val;
                changed = true;
            }
        } else if clicked {
            let step = ((max - min) / 10).max(1);
            let next = if *value >= max {
                min
            } else {
                (*value + step).min(max)
            };
            *value = next;
            changed = true;
        }

        if focused || hovered {
            self.canvas.stroke_rect(rect, 1, self.theme.accent);
        }

        let track_y = rect.y0 + h / 2 - 1;
        let target_w = ((((*value - min) as i64) * (track_w as i64)) / span) as i32;
        let filled_w = match self.anim.as_deref_mut() {
            Some(a) if !dragging => {
                (a.step_length(key, 0, target_w as f32, Motion::DEFAULT, Some(rect)) + 0.5) as i32
            }
            Some(a) => {
                let _ = a.step_length(key, 0, target_w as f32, Motion::new(0.01), Some(rect));
                target_w
            }
            None => target_w,
        };

        self.canvas
            .fill_rect(IRect::new(track_x0, track_y, track_w, 3), self.theme.bar_bg);
        self.canvas.stroke_rect(
            IRect::new(track_x0, track_y, track_w, 3),
            1,
            self.theme.border,
        );
        if filled_w > 0 {
            self.canvas.fill_rect(
                IRect::new(track_x0, track_y, filled_w, 3),
                self.theme.bar_fg,
            );
        }

        let knob_x = (track_x0 + filled_w - 2).clamp(rect.x0 + 1, rect.x1 - 6);
        let knob_color = if focused || hovered {
            self.theme.accent
        } else {
            self.theme.text
        };
        self.canvas
            .fill_rect(IRect::new(knob_x, rect.y0 + 1, 5, h - 2), knob_color);

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Compact embedded selector (`Label [< Value >]`) supporting click, `Confirm` cycle, and `Adjust` arrows (matches `cpui::Select`).
    pub fn select(
        &mut self,
        label: &str,
        options: &[&str],
        selected: &mut usize,
        width: i32,
    ) -> Response {
        let key = self.next_widget_key(b"sel");
        let h = (self.font.line_height() + 4).max(13);
        let rect = self.alloc_rect(width, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);

        let n = options.len().max(1);
        *selected = (*selected).min(n - 1);
        let mut changed = false;

        if focused && self.adjust_delta != 0 {
            let next = ((*selected as i32 + self.adjust_delta).rem_euclid(n as i32)) as usize;
            if next != *selected {
                *selected = next;
                changed = true;
            }
        } else if clicked {
            // Left half of box steps backward on pointer click; right half / Confirm key steps forward.
            let step_back = self.input.pointer.is_some_and(|(px, _)| {
                self.input.pointer_clicked && px < rect.x0 + rect.width() / 2
            });
            let next = if step_back {
                (*selected + n - 1) % n
            } else {
                (*selected + 1) % n
            };
            if next != *selected {
                *selected = next;
                changed = true;
            }
        }

        let hot = focused || hovered;
        let (lbl_w, th) = if label.is_empty() {
            (0, self.font.line_height())
        } else {
            let (w0, h0) = self.font.measure_line(label);
            (w0 + 4, h0)
        };
        if !label.is_empty() {
            let ty = rect.y0 + (h - th) / 2;
            draw_text_line(
                self.font,
                self.canvas,
                rect.x0,
                ty,
                label,
                self.theme.muted_text,
                None,
            );
        }

        let box_rect = IRect::new(rect.x0 + lbl_w, rect.y0, (width - lbl_w).max(24), h);
        let (bg, fg, bd) = if hot {
            (self.theme.accent, self.theme.accent_text, self.theme.border)
        } else {
            (self.theme.surface, self.theme.text, self.theme.border)
        };
        self.paint_box(box_rect, Some(bg), Some(bd), 1);

        // Animated slide-in micro-offset whenever selected index changes
        let anim_idx = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key, 0, *selected as f32, Motion::DEFAULT, Some(box_rect)),
            None => *selected as f32,
        };
        let slide_dx = (((*selected as f32) - anim_idx) * 6.0) as i32;

        let ty = box_rect.y0 + (h - th) / 2;
        draw_text_line(self.font, self.canvas, box_rect.x0 + 3, ty, "<", fg, None);
        draw_text_line(self.font, self.canvas, box_rect.x1 - 9, ty, ">", fg, None);

        if let Some(&opt) = options.get(*selected) {
            let (ow, _) = self.font.measure_line(opt);
            let ox = (box_rect.x0 + (box_rect.width() - ow) / 2 + slide_dx).clamp(
                box_rect.x0 + 10,
                (box_rect.x1 - 10 - ow).max(box_rect.x0 + 10),
            );
            draw_text_line(self.font, self.canvas, ox, ty, opt, fg, None);
        }

        Response {
            rect,
            clicked,
            changed,
            focused,
            hovered,
        }
    }

    /// Compact page switcher (`[<] 1 [2] 3 [>]`) with animated active page pill (matches `cpui::Pagination`).
    pub fn pagination(
        &mut self,
        current_page: &mut usize,
        total_pages: usize,
        width: i32,
    ) -> Response {
        let key = self.next_widget_key(b"page");
        let total = total_pages.max(1);
        *current_page = (*current_page).min(total - 1);
        let h = 12;
        let outer = self.alloc_rect(width, h);

        let btn_w = 13;
        let prev_rect = IRect::new(outer.x0, outer.y0, btn_w, h);
        let next_rect = IRect::new(outer.x1 - btn_w, outer.y0, btn_w, h);
        let (p_foc, p_hov, p_clk) = self.next_focus_hit(prev_rect);
        let (n_foc, n_hov, n_clk) = self.next_focus_hit(next_rect);

        let mut changed = false;
        if p_clk && *current_page > 0 {
            *current_page -= 1;
            changed = true;
        }
        if n_clk && *current_page + 1 < total {
            *current_page += 1;
            changed = true;
        }

        for (r, hot, sym) in [
            (prev_rect, p_foc || p_hov, "<"),
            (next_rect, n_foc || n_hov, ">"),
        ] {
            let (bg, fg) = if hot {
                (self.theme.accent, self.theme.accent_text)
            } else {
                (self.theme.surface, self.theme.text)
            };
            self.paint_box(r, Some(bg), Some(self.theme.border), 1);
            let (sw, sh) = self.font.measure_line(sym);
            draw_text_line(
                self.font,
                self.canvas,
                r.x0 + (r.width() - sw) / 2,
                r.y0 + (r.height() - sh) / 2,
                sym,
                fg,
                None,
            );
        }

        let mid_x0 = prev_rect.x1 + 2;
        let mid_w = (next_rect.x0 - 2 - mid_x0).max(12);
        let shown_pages = total.min(4);
        let start_page = (*current_page)
            .saturating_sub(shown_pages / 2)
            .min(total - shown_pages);
        let cell_w = mid_w / (shown_pages as i32);

        let rel_sel = (*current_page - start_page) as i32;
        let target_px = (mid_x0 + rel_sel * cell_w) as f32;
        let pill_x = match self.anim.as_deref_mut() {
            Some(a) => (a.step_length(key, 0, target_px, Motion::REVEAL, Some(outer)) + 0.5) as i32,
            None => mid_x0 + rel_sel * cell_w,
        };
        let pill = IRect::new(pill_x, outer.y0, cell_w, h);
        self.paint_box(pill, Some(self.theme.accent), Some(self.theme.border), 1);

        for i in 0..shown_pages {
            let p_idx = start_page + i;
            let cx0 = mid_x0 + (i as i32) * cell_w;
            let cell = IRect::new(cx0, outer.y0, cell_w, h);
            if self.input.pointer_clicked
                && self
                    .input
                    .pointer
                    .is_some_and(|(px, py)| cell.contains(px, py))
                && *current_page != p_idx
            {
                *current_page = p_idx;
                changed = true;
            }
            let mut num = FixedText::<6>::new();
            num.push_u32((p_idx + 1) as u32);
            let (tw, th) = self.font.measure_line(num.as_str());
            let tx = cx0 + (cell_w - tw) / 2;
            let ty = outer.y0 + (h - th) / 2;
            let mid = tx + tw / 2;
            let fg = if mid >= pill.x0 && mid < pill.x1 {
                self.theme.accent_text
            } else {
                self.theme.muted_text
            };
            draw_text_line(self.font, self.canvas, tx, ty, num.as_str(), fg, None);
        }

        Response {
            rect: outer,
            clicked: p_clk || n_clk || changed,
            changed,
            focused: p_foc || n_foc,
            hovered: p_hov || n_hov,
        }
    }

    /// Collapsible disclosure section with smoothly rotating chevron (`0° -> 90°`) and smoothly
    /// expanding/collapsing clipped body height (`0..=body_height`, matches `cpui::Collapsible`).
    pub fn collapsible(
        &mut self,
        title: &str,
        open: &mut bool,
        body_height: i32,
        f: impl FnOnce(&mut Ui<'_, ClippedCanvas<'_, C>>),
    ) -> Response {
        let key = self.next_widget_key(b"coll");
        let avail_w = self.available_rect().width();
        let hdr_h = (self.font.line_height() + 4).max(12);
        let hdr_rect = self.alloc_rect(avail_w, hdr_h);

        let (focused, hovered, clicked) = self.next_focus_hit(hdr_rect);
        if clicked {
            *open = !*open;
        }

        let dirty_est = IRect::new(hdr_rect.x0, hdr_rect.y0, avail_w, hdr_h + body_height + 2);
        let turn = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *open { 1.0 } else { 0.0 },
                Motion::REVEAL,
                Some(dirty_est),
            ),
            None => {
                if *open {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.surface, self.theme.text)
        };
        self.paint_box(hdr_rect, Some(bg), Some(self.theme.border), 1);

        draw_shapes_rotated(
            self.canvas,
            &IconName::ChevronRight.shapes(),
            hdr_rect.x0 + 2,
            hdr_rect.y0 + (hdr_h - 8) / 2,
            8,
            turn * 90.0,
            fg,
        );
        let (_, th) = self.font.measure_line(title);
        draw_text_line(
            self.font,
            self.canvas,
            hdr_rect.x0 + 13,
            hdr_rect.y0 + (hdr_h - th) / 2,
            title,
            fg,
            None,
        );

        let vis_h = ((body_height as f32) * turn + 0.5) as i32;
        if vis_h > 0 {
            // Allocate animated height without adding extra parent gap between header and body.
            let body_outer = IRect::new(hdr_rect.x0, self.cursor_y, avail_w, vis_h);
            self.cursor_y = body_outer.y1;
            self.canvas.fill_rect(body_outer, self.theme.bg);
            self.canvas.stroke_rect(body_outer, 1, self.theme.border);

            let inner_clip = IRect {
                x0: body_outer.x0 + 3,
                y0: body_outer.y0 + 2,
                x1: (body_outer.x1 - 3).max(body_outer.x0 + 3),
                y1: (body_outer.y1 - 1).max(body_outer.y0 + 2),
            };
            let full_virtual = IRect::new(
                inner_clip.x0,
                inner_clip.y0,
                inner_clip.width(),
                (body_height - 3).max(1),
            );
            let mut clipped = ClippedCanvas::new(self.canvas, inner_clip);
            let child_input = if *open { self.input } else { Input::default() };
            let mut child_ui = Ui {
                canvas: &mut clipped,
                anim: self.anim.as_deref_mut(),
                font: self.font,
                bounds: full_virtual,
                cursor_x: full_virtual.x0,
                cursor_y: full_virtual.y0,
                direction: Axis::Col,
                gap: 2,
                has_child: false,
                theme: self.theme,
                input: child_input,
                focus_index: if *open { self.focus_index } else { usize::MAX },
                focus_cursor: self.focus_cursor,
                adjust_delta: if *open { self.adjust_delta } else { 0 },
                anim_seq: self.anim_seq,
            };
            f(&mut child_ui);
            if *open {
                self.focus_cursor = child_ui.focus_cursor;
            }
            self.anim_seq = child_ui.anim_seq;
        }

        Response {
            rect: hdr_rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Accordion section where opening `index` automatically closes any other open section in sync (matches `cpui::Accordion`).
    pub fn accordion_item(
        &mut self,
        index: usize,
        active: &mut Option<usize>,
        title: &str,
        body_height: i32,
        f: impl FnOnce(&mut Ui<'_, ClippedCanvas<'_, C>>),
    ) -> Response {
        let mut is_open = *active == Some(index);
        let resp = self.collapsible(title, &mut is_open, body_height, f);
        if resp.changed {
            *active = if is_open { Some(index) } else { None };
        }
        resp
    }

    /// Hierarchical tree node row with indentation, animated disclosure arrow, and folder/file icon (matches `cpui::Tree`).
    pub fn tree_item(
        &mut self,
        depth: usize,
        label: &str,
        has_children: bool,
        expanded: &mut bool,
        selected: bool,
    ) -> Response {
        let key = self.next_widget_key(b"tree");
        let avail_w = self.available_rect().width();
        let h = (self.font.line_height() + 3).max(11);
        let rect = self.alloc_rect(avail_w, h);
        let (focused, hovered, clicked) = self.next_focus_hit(rect);
        if clicked && has_children {
            *expanded = !*expanded;
        }

        let turn = match self.anim.as_deref_mut() {
            Some(a) => a.step_range(
                key,
                0,
                if *expanded { 1.0 } else { 0.0 },
                Motion::REVEAL,
                Some(rect),
            ),
            None => {
                if *expanded {
                    1.0
                } else {
                    0.0
                }
            }
        };

        let (bg, fg) = if focused || hovered || selected {
            (self.theme.accent, self.theme.accent_text)
        } else {
            (self.theme.bg, self.theme.text)
        };
        self.canvas.fill_rect(rect, bg);

        let indent = rect.x0 + 2 + (depth as i32) * 8;
        let iy = rect.y0 + (h - 9).max(0) / 2;
        if has_children {
            draw_shapes_rotated(
                self.canvas,
                &IconName::ChevronRight.shapes(),
                indent,
                iy,
                8,
                turn * 90.0,
                fg,
            );
            let folder_shapes = if *expanded {
                IconName::FolderOpen.shapes()
            } else {
                IconName::Folder.shapes()
            };
            draw_shapes_rotated(self.canvas, &folder_shapes, indent + 9, iy, 9, 0.0, fg);
        } else {
            draw_shapes_rotated(
                self.canvas,
                &IconName::FileCode.shapes(),
                indent + 6,
                iy,
                9,
                0.0,
                fg,
            );
        }

        let text_x = indent + if has_children { 20 } else { 17 };
        let (_, th) = self.font.measure_line(label);
        draw_text_line(
            self.font,
            self.canvas,
            text_x,
            rect.y0 + (h - th) / 2,
            label,
            fg,
            None,
        );

        Response {
            rect,
            clicked,
            changed: clicked,
            focused,
            hovered,
        }
    }

    /// Stepper number input (`[-] 42 [+]`, matches `cpui::NumberInput`).
    pub fn number_input(
        &mut self,
        value: &mut i32,
        range: RangeInclusive<i32>,
        step: i32,
    ) -> Response {
        let min = *range.start();
        let max = *range.end();
        let step = step.max(1);
        *value = (*value).clamp(min, max);

        let mut changed = false;
        let mut any_clicked = false;
        let mut any_focused = false;
        let outer = self.row(Style::row().gap(2).h(13).w(66), |ui| {
            let dec = ui.button("-", Style::new().w(15).h(13));
            let mut num = FixedText::<12>::new();
            num.push_i32(*value);
            ui.label_with(
                num.as_str(),
                Style::new()
                    .w(32)
                    .h(13)
                    .px(3)
                    .py(3)
                    .bg(ui.theme.surface)
                    .border(ui.theme.border),
            );
            let inc = ui.button("+", Style::new().w(15).h(13));
            if dec.clicked() && *value > min {
                *value = (*value - step).max(min);
                changed = true;
            }
            if inc.clicked() && *value < max {
                *value = (*value + step).min(max);
                changed = true;
            }
            any_clicked = dec.clicked() || inc.clicked();
            any_focused = dec.focused() || inc.focused();
        });

        Response {
            rect: outer,
            clicked: any_clicked,
            changed,
            focused: any_focused,
            hovered: false,
        }
    }
}
