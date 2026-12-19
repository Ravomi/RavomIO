//! Host-side declarative UI hot-reload watcher, validator, and multi-tier frame renderer.
//!
//! Keeps all filesystem watching and host-side configuration parsing inside `ravomio-host`,
//! while rendering the exact same `#![no_std]` [`UiSpec`] into [`OsFramebuffer`] across
//! 1-bit OLED (`128×64`), RGB565 SPI TFT (`284×240`), and XRGB8888 desktop (`480×320`) targets.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ravomio_ui::declarative::{RenderSummary, ScreenTier, SpecError, UiSpec};
use ravomio_ui::pixel::{Color, Rgb565, Xrgb8888};
use ravomio_ui::render::{FrameStats, render_mono_pages, render_strips};
use ravomio_ui::{DamageList, IRect};

use crate::OsFramebuffer;

/// Target panel profile for host-side declarative hot-reload rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRenderTier {
    /// 128×64 1-bit monochrome OLED (`MonoPageSink`, 128-byte page buffer).
    Oled128x64Mono,
    /// 284×240 16-bit RGB565 SPI TFT (`DisplaySink<Rgb565>`, 4-line strip buffer).
    Tft284x240Rgb565,
    /// 480×320 32-bit XRGB8888 desktop/MPU (`DisplaySink<Xrgb8888>`, 4-line strip buffer).
    Desktop480x320Xrgb8888,
}

impl HostRenderTier {
    /// Physical pixel dimensions `(width, height)` for this tier.
    #[inline]
    pub const fn dimensions(self) -> (i32, i32) {
        match self {
            Self::Oled128x64Mono => (128, 64),
            Self::Tft284x240Rgb565 => (284, 240),
            Self::Desktop480x320Xrgb8888 => (480, 320),
        }
    }
}

/// Comparable frame result produced by a hot-reload render pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotReloadFrame {
    pub spec_hash: u64,
    pub frame_hash: u64,
    pub stats: FrameStats,
    pub summary: RenderSummary,
    pub width: i32,
    pub height: i32,
}

/// Error returned by [`DeclarativeHotReload`].
#[derive(Debug)]
pub enum HotReloadError {
    Io(io::Error),
    Spec(SpecError),
    NoActiveSpec,
}

impl fmt::Display for HotReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "hot-reload I/O error: {e}"),
            Self::Spec(e) => write!(f, "declarative spec error: {e:?}"),
            Self::NoActiveSpec => write!(f, "no active validated UiSpec loaded"),
        }
    }
}

impl std::error::Error for HotReloadError {}

impl From<io::Error> for HotReloadError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<SpecError> for HotReloadError {
    fn from(e: SpecError) -> Self {
        Self::Spec(e)
    }
}

/// Watches a declarative UI DSL file, validates edits, and preserves the last-known-good
/// [`UiSpec`] on parse/validation errors.
pub struct DeclarativeHotReload {
    path: PathBuf,
    last_mtime: Option<SystemTime>,
    last_raw_hash: Option<u64>,
    active_spec: Option<UiSpec>,
}

impl DeclarativeHotReload {
    /// Creates a hot-reload watcher for `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            last_mtime: None,
            last_raw_hash: None,
            active_spec: None,
        }
    }

    /// Watched file path.
    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Currently active validated [`UiSpec`], if any.
    #[inline]
    pub fn spec(&self) -> Option<&UiSpec> {
        self.active_spec.as_ref()
    }

    /// Hash of the last loaded raw DSL source.
    #[inline]
    pub fn spec_hash(&self) -> Option<u64> {
        self.last_raw_hash
    }

    /// Polls the watched file for changes, parsing and validating any new content.
    ///
    /// Returns `Ok(true)` if a new valid spec was loaded, `Ok(false)` if unchanged.
    /// On parse or validation errors, the previous valid `active_spec` is preserved.
    pub fn poll_reload(&mut self) -> Result<bool, HotReloadError> {
        let meta = fs::metadata(&self.path)?;
        let mtime = meta.modified().ok();
        let text = fs::read_to_string(&self.path)?;
        let raw_hash = fnv1a64(text.as_bytes());

        if self.last_mtime == mtime && self.last_raw_hash == Some(raw_hash) {
            return Ok(false);
        }

        self.last_mtime = mtime;
        let parsed = UiSpec::parse_dsl(&text)?;
        self.last_raw_hash = Some(raw_hash);
        self.active_spec = Some(parsed);
        Ok(true)
    }

    /// Renders the active [`UiSpec`] into `fb` for `tier` and returns a comparable [`HotReloadFrame`].
    pub fn render_frame(
        &self,
        fb: &mut OsFramebuffer,
        tier: HostRenderTier,
    ) -> Result<HotReloadFrame, HotReloadError> {
        let spec = self.active_spec.as_ref().ok_or(HotReloadError::NoActiveSpec)?;
        let (w, h) = tier.dimensions();
        fb.resize_panel(w, h);
        fb.clear_dirty_overlay();

        let screen = IRect::new(0, 0, w, h);
        let mut damage = DamageList::<8>::with_bounds(screen);
        damage.push(screen);

        let mut summary = RenderSummary::default();
        let stats = match tier {
            HostRenderTier::Oled128x64Mono => {
                let mut page_buf = [0u8; 128];
                render_mono_pages(&damage, 64, Color::BLACK, &mut page_buf, fb, |c| {
                    summary = spec.render(c, screen).unwrap_or_default();
                })
                .map_err(|_| io::Error::other("mono render failed"))?
            }
            HostRenderTier::Tft284x240Rgb565 => {
                let theme = spec.theme.resolve(
                    ScreenTier::from_rect(screen),
                    spec.accent_override,
                    spec.bar_fg_override,
                );
                let mut strip_buf = [Rgb565::BLACK; 284 * 4];
                render_strips(&damage, theme.bg, &mut strip_buf, fb, |c| {
                    summary = spec.render(c, screen).unwrap_or_default();
                })
                .map_err(|_| io::Error::other("rgb565 render failed"))?
            }
            HostRenderTier::Desktop480x320Xrgb8888 => {
                let theme = spec.theme.resolve(
                    ScreenTier::from_rect(screen),
                    spec.accent_override,
                    spec.bar_fg_override,
                );
                let mut strip_buf = [Xrgb8888::BLACK; 480 * 4];
                render_strips(&damage, theme.bg, &mut strip_buf, fb, |c| {
                    summary = spec.render(c, screen).unwrap_or_default();
                })
                .map_err(|_| io::Error::other("xrgb8888 render failed"))?
            }
        };

        let frame_hash = hash_u32_slice(fb.pixels());
        Ok(HotReloadFrame {
            spec_hash: self.last_raw_hash.unwrap_or(0),
            frame_hash,
            stats,
            summary,
            width: w,
            height: h,
        })
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn hash_u32_slice(pixels: &[u32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &px in pixels {
        for b in px.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}
