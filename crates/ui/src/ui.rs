//! `#![no_std]` CPUI immediate-mode layout, animation integration, and embedded component suite.
//!
//! Brings the ergonomic API, motion system, vector icons, and widget catalog of
//! [CPUI](https://cpui.io/zh-cn/components/) to `#![no_std]` zero-heap targets:
//! - **Layout & Containers**: `App`, `Ui`, `Style::column()/row()`, `container`, `col`, `row`,
//!   `card`, `divider`, `spacer`
//! - **Typography & Status**: `heading`, `label`, `muted`, `badge` (`Tone`), `kbd`, `alert`,
//!   `avatar` (`StatusState`), `skeleton`
//! - **Icons**: `icon`, `icon_rotated`, `icon_button` (298 vector icons via `cpui-icons`)
//! - **Actions & Inputs**: `button`, `button_variant` (`ButtonVariant`), `toggle`, `switch`
//!   (animated sliding knob), `checkbox` (animated check fill), `radio` (animated dot), `slider`
//!   (animated thumb), `number_input`, `select` (animated option transition)
//! - **Navigation & Disclosure**: `tabs` (gliding underline), `segmented` (gliding pill with
//!   dynamic contrast), `pagination` (gliding page pill), `steps`, `collapsible` (rotating
//!   chevron + clipped smooth height reveal), `accordion_item`, `tree_item`
//! - **Data, Charts & Overlays**: `progress` / `bar` / `bar_framed` (smooth easing), `spinner`,
//!   `gauge` (240° animated arc dial + needle), `table`, `list` (smooth pixel-gliding scroll +
//!   scrollbar), `canvas_area`, `toast` (spring slide-in overlay), `dialog` (modal popup)

use core::f32::consts::PI;
use core::ops::RangeInclusive;

use crate::icons::{IconName, Shape};

use crate::IRect;
use crate::font::{FONT_5X7, TextFont, draw_text_line, draw_text_wrapped, measure_text_wrapped};
use crate::icon::draw_shapes_rotated;
use crate::motion::{AnimContext, AnimKey, Motion};
use crate::pixel::Color;
use crate::surface::{Canvas, ClippedCanvas};
use crate::text::FixedText;

/// Application trait mirroring upstream `cpui::App`, generic over any [`Canvas`] surface.
pub trait App {
    /// Declares and renders the immediate-mode interface for the current strip, page, or frame.
    fn ui<C: Canvas + ?Sized>(&mut self, ui: &mut Ui<'_, C>);
}

/// Semantic status tone for [`Ui::badge`], [`Ui::alert`], and [`Ui::toast`] (matches `cpui::Tone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Tone {
    #[default]
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

/// Visual prominence variant for [`Ui::button_variant`] and [`Ui::icon_button`] (matches `cpui::ButtonVariant`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ButtonVariant {
    Primary,
    #[default]
    Secondary,
    Outline,
    Ghost,
    Danger,
}

/// Presence / node state dot for [`Ui::avatar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StatusState {
    #[default]
    Online,
    Busy,
    Warning,
    Offline,
}

/// Result returned by [`Ui::dialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DialogAction {
    #[default]
    None,
    Confirmed,
    Cancelled,
}

/// Color theme shared across monochrome and color targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub muted_text: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub bar_bg: Color,
    pub bar_fg: Color,
    pub warning: Color,
    pub danger: Color,
}

impl Theme {
    /// High-contrast 1-bit monochrome theme for u8g2-class OLEDs (SSD1306 / SH1106 / CH1116).
    pub const MONO: Self = Self {
        bg: Color::BLACK,
        surface: Color::BLACK,
        border: Color::WHITE,
        text: Color::WHITE,
        muted_text: Color::WHITE,
        accent: Color::WHITE,
        accent_text: Color::BLACK,
        bar_bg: Color::BLACK,
        bar_fg: Color::WHITE,
        warning: Color::WHITE,
        danger: Color::WHITE,
    };

    /// Inverted daylight monochrome theme (black ink on white background).
    pub const MONO_LIGHT: Self = Self {
        bg: Color::WHITE,
        surface: Color::WHITE,
        border: Color::BLACK,
        text: Color::BLACK,
        muted_text: Color::BLACK,
        accent: Color::BLACK,
        accent_text: Color::WHITE,
        bar_bg: Color::WHITE,
        bar_fg: Color::BLACK,
        warning: Color::BLACK,
        danger: Color::BLACK,
    };

    /// Modern dark color theme for RGB565 MCUs, Linux MPUs, and desktop windows.
    pub const DARK: Self = Self {
        bg: Color::from_hex(0x10131A),
        surface: Color::from_hex(0x1C222E),
        border: Color::from_hex(0x364154),
        text: Color::from_hex(0xEEF2F7),
        muted_text: Color::from_hex(0x9AA6B8),
        accent: Color::from_hex(0x3B82F6),
        accent_text: Color::WHITE,
        bar_bg: Color::from_hex(0x252D3D),
        bar_fg: Color::from_hex(0x22C55E),
        warning: Color::from_hex(0xF59E0B),
        danger: Color::from_hex(0xEF4444),
    };

    /// Whether this theme targets a 1-bit monochrome display.
    #[inline]
    pub const fn is_mono(&self) -> bool {
        self.bg.r == self.bg.g
            && self.bg.g == self.bg.b
            && (self.bg.r == 0 || self.bg.r == 255)
            && self.accent.r == self.text.r
    }

    /// Resolves `(bg, fg, border)` colors for a semantic [`Tone`].
    pub const fn tone_colors(&self, tone: Tone) -> (Color, Color, Color) {
        if self.is_mono() {
            return match tone {
                Tone::Neutral | Tone::Info => (self.surface, self.text, self.border),
                Tone::Success | Tone::Warning | Tone::Danger => {
                    (self.accent, self.accent_text, self.border)
                }
            };
        }
        match tone {
            Tone::Neutral => (self.surface, self.text, self.border),
            Tone::Info => (
                Color::from_hex(0x1E3A5F),
                Color::from_hex(0x93C5FD),
                self.accent,
            ),
            Tone::Success => (
                Color::from_hex(0x143824),
                Color::from_hex(0x86EFAC),
                self.bar_fg,
            ),
            Tone::Warning => (
                Color::from_hex(0x3B2A11),
                Color::from_hex(0xFDE68A),
                self.warning,
            ),
            Tone::Danger => (
                Color::from_hex(0x3F181C),
                Color::from_hex(0xFCA5A5),
                self.danger,
            ),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::DARK
    }
}

/// Immediate-mode per-frame input snapshot (unifies mouse, touch, keypad, and rotary encoder).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Input {
    /// Current pointer/touch position in physical pixels, if any.
    pub pointer: Option<(i32, i32)>,
    /// Pointer/touch is currently held down.
    pub pointer_down: bool,
    /// Pointer/touch was clicked/released this frame.
    pub pointer_clicked: bool,
    /// Confirm key / rotary encoder press this frame.
    pub confirm: bool,
}

/// Inline interaction result returned by widgets (CPUI immediate-mode style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Response {
    pub rect: IRect,
    pub clicked: bool,
    pub changed: bool,
    pub focused: bool,
    pub hovered: bool,
}

impl Response {
    #[inline]
    pub const fn clicked(self) -> bool {
        self.clicked
    }

    #[inline]
    pub const fn changed(self) -> bool {
        self.changed
    }

    #[inline]
    pub const fn focused(self) -> bool {
        self.focused
    }
}

/// Layout axis direction for [`Style::column`] / [`Style::row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    #[default]
    Col,
    Row,
}

/// Chained layout & appearance style (`Style::column().p(8).gap(4).bg(...)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub axis: Axis,
    pub pad_x: i32,
    pub pad_y: i32,
    pub gap: i32,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub bg: Option<Color>,
    pub border: Option<Color>,
    pub fg: Option<Color>,
    pub rounded: u8,
}

impl Style {
    #[inline]
    pub const fn new() -> Self {
        Self {
            axis: Axis::Col,
            pad_x: 0,
            pad_y: 0,
            gap: 0,
            width: None,
            height: None,
            bg: None,
            border: None,
            fg: None,
            rounded: 0,
        }
    }

    /// Vertical column container style (matches `cpui::Style::column()`).
    #[inline]
    pub const fn column() -> Self {
        Self::new()
    }

    /// Horizontal row container style (matches `cpui::Style::row()`).
    #[inline]
    pub const fn row() -> Self {
        let mut s = Self::new();
        s.axis = Axis::Row;
        s
    }

    #[inline]
    pub const fn p(mut self, pad: i32) -> Self {
        self.pad_x = pad;
        self.pad_y = pad;
        self
    }

    #[inline]
    pub const fn px(mut self, pad_x: i32) -> Self {
        self.pad_x = pad_x;
        self
    }

    #[inline]
    pub const fn py(mut self, pad_y: i32) -> Self {
        self.pad_y = pad_y;
        self
    }

    #[inline]
    pub const fn gap(mut self, gap: i32) -> Self {
        self.gap = gap;
        self
    }

    #[inline]
    pub const fn w(mut self, width: i32) -> Self {
        self.width = Some(width);
        self
    }

    #[inline]
    pub const fn h(mut self, height: i32) -> Self {
        self.height = Some(height);
        self
    }

    #[inline]
    pub const fn bg(mut self, color: Color) -> Self {
        self.bg = Some(color);
        self
    }

    #[inline]
    pub const fn border(mut self, color: Color) -> Self {
        self.border = Some(color);
        self
    }

    #[inline]
    pub const fn fg(mut self, color: Color) -> Self {
        self.fg = Some(color);
        self
    }

    /// Pixel chamfer corner radius (`0` = sharp, `>= 1` = crisp 1px pixel-art rounded corners).
    #[inline]
    pub const fn rounded(mut self, radius: u8) -> Self {
        self.rounded = radius;
        self
    }
}

/// Immediate-mode UI builder bound to a [`Canvas`] (strip, OLED page, or full surface).
pub struct Ui<'a, C: Canvas + ?Sized> {
    canvas: &'a mut C,
    anim: Option<&'a mut (dyn AnimContext + 'static)>,
    font: &'static dyn TextFont,
    bounds: IRect,
    cursor_x: i32,
    cursor_y: i32,
    direction: Axis,
    gap: i32,
    has_child: bool,
    theme: Theme,
    input: Input,
    focus_index: usize,
    focus_cursor: usize,
    adjust_delta: i32,
    anim_seq: usize,
}

impl<'a, C: Canvas + ?Sized> Ui<'a, C> {
    /// Creates a root UI context covering `screen` (vertical column layout by default).
    pub fn new(canvas: &'a mut C, screen: IRect, theme: Theme, input: Input) -> Self {
        Self {
            canvas,
            anim: None,
            font: &FONT_5X7,
            bounds: screen,
            cursor_x: screen.x0,
            cursor_y: screen.y0,
            direction: Axis::Col,
            gap: 0,
            has_child: false,
            theme,
            input,
            focus_index: 0,
            focus_cursor: 0,
            adjust_delta: 0,
            anim_seq: 0,
        }
    }

    /// Selects the active [`TextFont`] (e.g. [`crate::FONT_CJK_12_1BPP`], [`crate::FONT_CJK_15_4BPP`], [`crate::FONT_CJK_20_4BPP`]).
    #[inline]
    pub fn with_font(mut self, font: &'static dyn TextFont) -> Self {
        self.font = font;
        self
    }

    /// Dynamically switches the active [`TextFont`] for subsequent widgets in this container.
    #[inline]
    pub fn set_font(&mut self, font: &'static dyn TextFont) {
        self.font = font;
    }

    /// Active [`TextFont`] reference.
    #[inline]
    pub fn font(&self) -> &'static dyn TextFont {
        self.font
    }

    /// Temporarily overrides [`Self::font`] inside `f`, restoring the previous font afterwards.
    pub fn with_scoped_font(&mut self, font: &'static dyn TextFont, f: impl FnOnce(&mut Self)) {
        let prev = self.font;
        self.font = font;
        f(self);
        self.font = prev;
    }

    /// Attaches a zero-heap [`crate::Animator`] enabling automatic widget & custom animations.
    #[inline]
    pub fn with_animator(mut self, anim: &'a mut (dyn AnimContext + 'static)) -> Self {
        self.anim = Some(anim);
        self
    }

    /// Sets the currently focused interactive widget index (for keypad/encoder navigation).
    #[inline]
    pub fn with_focus(mut self, focus_index: usize) -> Self {
        self.focus_index = focus_index;
        self
    }

    /// Attaches an encoder/arrow value adjustment delta for focused sliders, selects & steppers.
    #[inline]
    pub fn with_adjust(mut self, delta: i32) -> Self {
        self.adjust_delta = delta;
        self
    }

    /// Current theme.
    #[inline]
    pub const fn theme(&self) -> Theme {
        self.theme
    }

    /// Underlying canvas reference.
    #[inline]
    pub fn canvas_mut(&mut self) -> &mut C {
        self.canvas
    }

    /// Total interactive widgets visited so far (useful for wrapping rotary encoder focus).
    #[inline]
    pub const fn focusable_count(&self) -> usize {
        self.focus_cursor
    }

    /// Remaining layout area inside this container.
    #[inline]
    pub const fn available_rect(&self) -> IRect {
        IRect {
            x0: self.cursor_x,
            y0: self.cursor_y,
            x1: self.bounds.x1,
            y1: self.bounds.y1,
        }
    }

    fn next_widget_key(&mut self, tag: &[u8]) -> AnimKey {
        let seq = self.anim_seq;
        self.anim_seq = self.anim_seq.wrapping_add(1);
        AnimKey::from_bytes(tag).with_index(seq)
    }

    /// Eases a scalar value toward `target` using [`Motion::DEFAULT`] (`120 ms` `EaseOut`, matches `cpui::Ui::animate`).
    ///
    /// Automatically marks the current container bounds dirty while the transition is in flight.
    pub fn animate(&mut self, key: impl Into<AnimKey>, target: f32) -> f32 {
        self.animate_with(key, target, Motion::DEFAULT)
    }

    /// Eases a scalar value toward `target` with custom [`Motion`] (`seconds` + [`crate::Easing`], matches `cpui::Ui::animate_with`).
    pub fn animate_with(&mut self, key: impl Into<AnimKey>, target: f32, motion: Motion) -> f32 {
        let dirty = self.bounds;
        match self.anim.as_deref_mut() {
            Some(a) => a.step_range(key.into(), 0, target, motion, Some(dirty)),
            None => target,
        }
    }

    /// Eases a boolean state between `0.0` (`false`) and `1.0` (`true`) with `motion`.
    pub fn animate_bool(&mut self, key: impl Into<AnimKey>, on: bool, motion: Motion) -> f32 {
        self.animate_with(key, if on { 1.0 } else { 0.0 }, motion)
    }

    /// Eases a pixel coordinate or length toward `target` where the whole move takes `motion.seconds`.
    pub fn animate_length(&mut self, key: impl Into<AnimKey>, target: f32, motion: Motion) -> f32 {
        let dirty = self.bounds;
        match self.anim.as_deref_mut() {
            Some(a) => a.step_length(key.into(), 0, target, motion, Some(dirty)),
            None => target,
        }
    }

    fn alloc_rect(&mut self, w: i32, h: i32) -> IRect {
        if self.has_child {
            match self.direction {
                Axis::Col => self.cursor_y = self.cursor_y.saturating_add(self.gap),
                Axis::Row => self.cursor_x = self.cursor_x.saturating_add(self.gap),
            }
        }
        let rect = IRect::new(self.cursor_x, self.cursor_y, w.max(0), h.max(0));
        match self.direction {
            Axis::Col => self.cursor_y = rect.y1,
            Axis::Row => self.cursor_x = rect.x1,
        }
        self.has_child = true;
        rect
    }

    fn paint_box(&mut self, rect: IRect, bg: Option<Color>, border: Option<Color>, rounded: u8) {
        if rect.is_empty() {
            return;
        }
        if rounded == 0 || rect.width() < 4 || rect.height() < 4 {
            if let Some(bg_c) = bg {
                self.canvas.fill_rect(rect, bg_c);
            }
            if let Some(bd_c) = border {
                self.canvas.stroke_rect(rect, 1, bd_c);
            }
        } else {
            if let Some(bg_c) = bg {
                self.canvas.fill_rect(
                    IRect::new(rect.x0 + 1, rect.y0, rect.width() - 2, rect.height()),
                    bg_c,
                );
                self.canvas.fill_rect(
                    IRect::new(rect.x0, rect.y0 + 1, rect.width(), rect.height() - 2),
                    bg_c,
                );
            }
            if let Some(bd_c) = border {
                self.canvas
                    .draw_hline(rect.x0 + 1, rect.y0, rect.width() - 2, bd_c);
                self.canvas
                    .draw_hline(rect.x0 + 1, rect.y1 - 1, rect.width() - 2, bd_c);
                self.canvas
                    .draw_vline(rect.x0, rect.y0 + 1, rect.height() - 2, bd_c);
                self.canvas
                    .draw_vline(rect.x1 - 1, rect.y0 + 1, rect.height() - 2, bd_c);
            }
        }
    }

    fn build_container(
        &mut self,
        direction: Axis,
        style: Style,
        f: impl FnOnce(&mut Ui<'_, C>),
    ) -> IRect {
        let avail = self.available_rect();
        let w = style.width.unwrap_or_else(|| avail.width());
        let h = style.height.unwrap_or_else(|| avail.height());
        let outer = self.alloc_rect(w, h);

        self.paint_box(outer, style.bg, style.border, style.rounded);

        let inner = IRect {
            x0: outer.x0 + style.pad_x,
            y0: outer.y0 + style.pad_y,
            x1: (outer.x1 - style.pad_x).max(outer.x0 + style.pad_x),
            y1: (outer.y1 - style.pad_y).max(outer.y0 + style.pad_y),
        };

        let mut child = Ui {
            canvas: self.canvas,
            anim: self.anim.as_deref_mut(),
            font: self.font,
            bounds: inner,
            cursor_x: inner.x0,
            cursor_y: inner.y0,
            direction,
            gap: style.gap,
            has_child: false,
            theme: self.theme,
            input: self.input,
            focus_index: self.focus_index,
            focus_cursor: self.focus_cursor,
            adjust_delta: self.adjust_delta,
            anim_seq: self.anim_seq,
        };
        f(&mut child);
        self.focus_cursor = child.focus_cursor;
        self.anim_seq = child.anim_seq;
        outer
    }

    /// Places a sub-UI directly at absolute physical coordinates `rect` (used by Visual UI Designer
    /// layouts and free-form HUD overlays while sharing focus, input, font, and [`crate::Animator`]).
    pub fn at(&mut self, rect: IRect, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        let mut child = Ui {
            canvas: self.canvas,
            anim: self.anim.as_deref_mut(),
            font: self.font,
            bounds: rect,
            cursor_x: rect.x0,
            cursor_y: rect.y0,
            direction: Axis::Col,
            gap: 2,
            has_child: false,
            theme: self.theme,
            input: self.input,
            focus_index: self.focus_index,
            focus_cursor: self.focus_cursor,
            adjust_delta: self.adjust_delta,
            anim_seq: self.anim_seq,
        };
        f(&mut child);
        self.focus_cursor = child.focus_cursor;
        self.anim_seq = child.anim_seq;
        rect
    }

    /// Generic container using `style.axis` (`Style::column()` or `Style::row()`, matches `cpui`).
    pub fn container(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(style.axis, style, f)
    }

    /// Vertical stack container (`col`).
    pub fn col(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(Axis::Col, style, f)
    }

    /// Horizontal stack container (`row`).
    pub fn row(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        self.build_container(Axis::Row, style, f)
    }

    /// Elevated surface card container (`surface` fill + `1px` border + padding).
    pub fn card(&mut self, style: Style, f: impl FnOnce(&mut Ui<'_, C>)) -> IRect {
        let s = Style {
            bg: Some(style.bg.unwrap_or(self.theme.surface)),
            border: Some(style.border.unwrap_or(self.theme.border)),
            pad_x: if style.pad_x == 0 { 6 } else { style.pad_x },
            pad_y: if style.pad_y == 0 { 5 } else { style.pad_y },
            gap: if style.gap == 0 { 4 } else { style.gap },
            ..style
        };
        self.build_container(s.axis, s, f)
    }

    /// Advances layout cursor by `size` pixels along the current axis.
    pub fn spacer(&mut self, size: i32) {
        if size <= 0 {
            return;
        }
        match self.direction {
            Axis::Col => self.cursor_y = self.cursor_y.saturating_add(size),
            Axis::Row => self.cursor_x = self.cursor_x.saturating_add(size),
        }
    }

    /// Draws a 1-pixel separator line spanning the available cross-axis dimension.
    pub fn divider(&mut self) -> IRect {
        let avail = self.available_rect();
        let rect = match self.direction {
            Axis::Col => self.alloc_rect(avail.width(), 1),
            Axis::Row => self.alloc_rect(1, avail.height()),
        };
        self.canvas.fill_rect(rect, self.theme.border);
        rect
    }

    /// Vector icon from [`crate::icons::IconName`] rendered at `size × size` physical pixels (matches `cpui::Ui::icon`).
    #[inline]
    pub fn icon(&mut self, name: IconName, size: i32, color: Color) -> Response {
        let rect = self.alloc_rect(size, size);
        draw_shapes_rotated(
            self.canvas,
            &name.shapes(),
            rect.x0,
            rect.y0,
            size,
            0.0,
            color,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Rotated vector icon (`angle_deg` clockwise) — great for spinning `Loader`/`Refresh` or disclosure chevrons.
    #[inline]
    pub fn icon_rotated(
        &mut self,
        name: IconName,
        size: i32,
        angle_deg: f32,
        color: Color,
    ) -> Response {
        let rect = self.alloc_rect(size, size);
        draw_shapes_rotated(
            self.canvas,
            &name.shapes(),
            rect.x0,
            rect.y0,
            size,
            angle_deg,
            color,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Emphasized section heading with subtle accent underline bar (matches `cpui::Ui::heading`).
    pub fn heading(&mut self, text: &str) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let rect = self.alloc_rect(tw, th + 3);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0,
            rect.y0,
            text,
            self.theme.text,
            None,
        );
        self.canvas
            .draw_hline(rect.x0, rect.y0 + th + 1, tw.min(32), self.theme.accent);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Renders a text label using the active [`TextFont`].
    pub fn label(&mut self, text: &str) -> Response {
        self.label_with(text, Style::new())
    }

    /// Secondary muted text label.
    pub fn muted(&mut self, text: &str) -> Response {
        self.label_with(text, Style::new().fg(self.theme.muted_text))
    }

    /// Renders a single-line text label with an explicit [`TextFont`] (e.g. `12px`/`15px`/`20px` CJK AA font).
    pub fn text_sized(
        &mut self,
        text: &str,
        font: &'static dyn TextFont,
        color: Color,
    ) -> Response {
        let (tw, th) = font.measure_line(text);
        let rect = self.alloc_rect(tw, th);
        draw_text_line(font, self.canvas, rect.x0, rect.y0, text, color, None);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Multi-line auto-wrapped paragraph supporting mixed Chinese CJK + English word wrapping!
    pub fn paragraph(&mut self, text: &str, max_width: Option<i32>) -> IRect {
        let avail_w = max_width
            .unwrap_or_else(|| self.available_rect().width())
            .max(12);
        let (_, total_h) = measure_text_wrapped(self.font, text, avail_w);
        let rect = self.alloc_rect(avail_w, total_h);
        if !rect.intersect(self.canvas.clip_rect()).is_empty() {
            draw_text_wrapped(
                self.font,
                self.canvas,
                rect.x0,
                rect.y0,
                avail_w,
                text,
                self.theme.text,
            );
        }
        rect
    }

    /// Renders a styled text label.
    pub fn label_with(&mut self, text: &str, style: Style) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let w = style.width.unwrap_or(tw + style.pad_x * 2);
        let h = style.height.unwrap_or(th + style.pad_y * 2);
        let rect = self.alloc_rect(w, h);
        self.paint_box(rect, style.bg, style.border, style.rounded);
        let fg = style.fg.unwrap_or(self.theme.text);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + style.pad_x,
            rect.y0 + style.pad_y,
            text,
            fg,
            None,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Semantic pill/chip status badge (matches `cpui::Badge` + `cpui::Tone`).
    pub fn badge(&mut self, text: &str, tone: Tone) -> Response {
        let (tw, th) = self.font.measure_line(text);
        let (bg, fg, border) = self.theme.tone_colors(tone);
        let rect = self.alloc_rect(tw + 8, th + 4);
        self.paint_box(rect, Some(bg), Some(border), 1);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 4,
            rect.y0 + 2,
            text,
            fg,
            None,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Compact user / node avatar chip with live [`StatusState`] corner dot (matches `cpui::Avatar`).
    pub fn avatar(&mut self, initials: &str, status: StatusState) -> Response {
        let fh = self.font.line_height();
        let h = (fh + 6).max(13);
        let w = (h + 3).max(16);
        let rect = self.alloc_rect(w, h);
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.border), 1);
        let mut short = FixedText::<8>::new();
        for ch in initials.chars().take(2) {
            let _ = short.push_str(ch.encode_utf8(&mut [0; 4]));
        }
        let (tw, th) = self.font.measure_line(short.as_str());
        let tx = rect.x0 + (rect.width() - tw).max(0) / 2;
        let ty = rect.y0 + (rect.height() - th).max(0) / 2;
        draw_text_line(
            self.font,
            self.canvas,
            tx,
            ty,
            short.as_str(),
            self.theme.text,
            None,
        );

        let dot_color = if self.theme.is_mono() {
            match status {
                StatusState::Offline => self.theme.bg,
                _ => self.theme.accent,
            }
        } else {
            match status {
                StatusState::Online => self.theme.bar_fg,
                StatusState::Busy => self.theme.danger,
                StatusState::Warning => self.theme.warning,
                StatusState::Offline => self.theme.muted_text,
            }
        };
        let dot = IRect::new(rect.x1 - 4, rect.y1 - 4, 3, 3);
        self.canvas.fill_rect(dot, dot_color);
        if status == StatusState::Offline {
            self.canvas.stroke_rect(dot, 1, self.theme.border);
        }
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Animated sweeping shimmer placeholder bar for loading states (matches `cpui::Ui::skeleton`).
    pub fn skeleton(&mut self, width: i32, height: i32, phase: u32) -> IRect {
        let rect = self.alloc_rect(width, height);
        self.paint_box(rect, Some(self.theme.surface), Some(self.theme.border), 1);
        let inner_w = (width - 4).max(1);
        let band_w = (inner_w / 3).max(4);
        let travel = (inner_w + band_w) as u32;
        let pos = ((phase * 3) % travel.max(1)) as i32 - band_w;
        let x0 = (rect.x0 + 2 + pos).clamp(rect.x0 + 1, rect.x1 - 1);
        let x1 = (rect.x0 + 2 + pos + band_w).clamp(rect.x0 + 1, rect.x1 - 1);
        if x1 > x0 && rect.height() > 2 {
            let shimmer_c = if self.theme.is_mono() {
                self.theme.accent
            } else {
                self.theme.surface.lerp(self.theme.border, 0.75)
            };
            self.canvas.fill_rect(
                IRect {
                    x0,
                    y0: rect.y0 + 1,
                    x1,
                    y1: rect.y1 - 1,
                },
                shimmer_c,
            );
        }
        rect
    }

    /// Keycap shortcut indicator (`[UP]`, `[OK]`, `[TAB]`, matches `cpui::Kbd`).
    pub fn kbd(&mut self, key: &str) -> Response {
        let (tw, th) = self.font.measure_line(key);
        let rect = self.alloc_rect(tw + 6, th + 4);
        self.canvas.fill_rect(rect, self.theme.surface);
        self.canvas.stroke_rect(rect, 1, self.theme.border);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 3,
            rect.y0 + 2,
            key,
            self.theme.muted_text,
            None,
        );
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Callout alert banner with left accent stripe and automatic multi-line CJK/word wrapping (matches `cpui::Alert`).
    pub fn alert(&mut self, tone: Tone, title: &str, message: &str) -> IRect {
        let (bg, fg, border) = self.theme.tone_colors(tone);
        let avail_w = self.available_rect().width();
        let fh = self.font.line_height();
        let has_msg = !message.is_empty();
        let inner_txt_w = (avail_w - 10).max(12);
        let msg_h = if has_msg {
            measure_text_wrapped(self.font, message, inner_txt_w).1
        } else {
            0
        };
        let h = if has_msg {
            (fh + msg_h + 9).max(24)
        } else {
            (fh + 6).max(13)
        };
        let rect = self.alloc_rect(avail_w, h);
        self.canvas.fill_rect(rect, bg);
        self.canvas.stroke_rect(rect, 1, border);
        self.canvas
            .fill_rect(IRect::new(rect.x0, rect.y0, 3, rect.height()), border);
        draw_text_line(
            self.font,
            self.canvas,
            rect.x0 + 6,
            rect.y0 + 3,
            title,
            fg,
            None,
        );
        if has_msg {
            draw_text_wrapped(
                self.font,
                self.canvas,
                rect.x0 + 6,
                rect.y0 + fh + 6,
                inner_txt_w,
                message,
                self.theme.text,
            );
        }
        rect
    }

    /// Renders an opaque horizontal progress bar compatible with [`IRect::bar_damage`].
    pub fn bar(&mut self, width: i32, height: i32, filled_px: u32) -> Response {
        let key = self.next_widget_key(b"bar");
        let rect = self.alloc_rect(width, height);
        let shown_px = match self.anim.as_deref_mut() {
            Some(a) => {
                (a.step_length(key, 0, filled_px as f32, Motion::REVEAL, Some(rect)) + 0.5) as u32
            }
            None => filled_px,
        };
        self.canvas
            .draw_bar(rect, shown_px, self.theme.bar_fg, self.theme.bar_bg);
        Response {
            rect,
            ..Response::default()
        }
    }

    /// Renders a 1px-framed opaque horizontal progress bar compatible with [`IRect::bar_damage`].
    pub fn bar_framed(
        &mut self,
        width: i32,
        height: i32,
        filled_px: u32,
        border: Color,
    ) -> Response {
        let key = self.next_widget_key(b"bar_framed");
        let outer = self.alloc_rect(width, height);
        self.canvas.stroke_rect(outer, 1, border);
        let inner = IRect {
            x0: outer.x0 + 1,
            y0: outer.y0 + 1,
            x1: (outer.x1 - 1).max(outer.x0 + 1),
            y1: (outer.y1 - 1).max(outer.y0 + 1),
        };
        let shown_px = match self.anim.as_deref_mut() {
            Some(a) => {
                (a.step_length(key, 0, filled_px as f32, Motion::REVEAL, Some(inner)) + 0.5) as u32
            }
            None => filled_px,
        };
        self.canvas
            .draw_bar(inner, shown_px, self.theme.bar_fg, self.theme.bar_bg);
        Response {
            rect: inner,
            ..Response::default()
        }
    }

    /// Percentage progress component (`0..=100`, smoothly eases when [`crate::Animator`] is attached).
    pub fn progress(&mut self, width: i32, height: i32, percent: u8) -> Response {
        let pct = percent.min(100) as i32;
        let inner_w = (width - 2).max(0);
        let filled = ((inner_w * pct) / 100).max(0) as u32;
        self.bar_framed(width, height, filled, self.theme.border)
    }

    fn next_focus_hit(&mut self, rect: IRect) -> (bool, bool, bool) {
        let my_idx = self.focus_cursor;
        self.focus_cursor += 1;
        let hovered = self
            .input
            .pointer
            .is_some_and(|(px, py)| rect.contains(px, py));
        let focused = my_idx == self.focus_index;
        let clicked = (hovered && self.input.pointer_clicked) || (focused && self.input.confirm);
        (focused, hovered, clicked)
    }
}

mod controls;
mod presentation;
