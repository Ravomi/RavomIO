#![no_std]
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_10X20},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Baseline, Text},
};

pub const WIDTH: usize = 284;
pub const HEIGHT: usize = 240;
const ROWS: usize = 4;
pub const BYTES: usize = WIDTH * ROWS * 2;

#[derive(Clone, Copy)]
pub enum Widget<'a, A> {
    Heading(&'a str),
    Progress(u8, u8),
    Button(&'a str, A),
}

pub fn press<A: Copy>(widgets: &[Widget<'_, A>], index: usize) -> Option<A> {
    widgets
        .iter()
        .filter_map(|w| match w {
            Widget::Button(_, a) => Some(*a),
            _ => None,
        })
        .nth(index)
}

struct Stripe {
    top: i32,
    bytes: [u8; BYTES],
}
impl Dimensions for Stripe {
    fn bounding_box(&self) -> Rectangle {
        Rectangle::new(
            Point::new(0, self.top),
            Size::new(WIDTH as u32, ROWS as u32),
        )
    }
}
impl DrawTarget for Stripe {
    type Color = Rgb565;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        let bounds = self.bounding_box();
        for Pixel(p, c) in pixels {
            if bounds.contains(p) {
                let i = 2 * ((p.y - self.top) as usize * WIDTH + p.x as usize);
                self.bytes[i..i + 2].copy_from_slice(&c.into_storage().to_be_bytes());
            }
        }
        Ok(())
    }
}
impl Stripe {
    fn bar(&mut self, y: i32, width: u32, color: Rgb565) {
        Rectangle::new(Point::new(16, y), Size::new(width, 32))
            .intersection(&self.bounding_box())
            .into_styled(PrimitiveStyle::with_fill(color))
            .draw(self)
            .unwrap();
    }
    fn label(&mut self, y: i32, s: &str) {
        Text::with_baseline(
            s,
            Point::new(24, y + 6),
            MonoTextStyle::new(&FONT_10X20, Rgb565::WHITE),
            Baseline::Top,
        )
        .draw(self)
        .unwrap();
    }
}
/// Stream big-endian RGB565, with a single four-row scratch buffer.
pub fn render<A>(widgets: &[Widget<'_, A>], mut send: impl FnMut(&[u8; BYTES])) {
    let mut stripe = Stripe {
        top: 0,
        bytes: [0; BYTES],
    };
    for top in (0..HEIGHT).step_by(ROWS) {
        stripe.top = top as i32;
        stripe.bytes.fill(0);
        for (i, w) in widgets.iter().take(5).enumerate() {
            let y = 12 + 44 * i as i32;
            if stripe.top >= y + 32 || stripe.top + ROWS as i32 <= y {
                continue;
            }
            match w {
                Widget::Heading(s) => stripe.label(y, s),
                Widget::Progress(n, max) => {
                    stripe.bar(y, 252, Rgb565::new(3, 8, 6));
                    stripe.bar(
                        y,
                        252 * u32::from(*n.min(max)) / u32::from((*max).max(1)),
                        Rgb565::CYAN,
                    );
                }
                Widget::Button(s, _) => {
                    stripe.bar(y, 252, Rgb565::new(4, 20, 24));
                    stripe.label(y, s);
                }
            }
        }
        send(&stripe.bytes);
    }
}
#[test]
fn pixels_and_input() {
    let view = [
        Widget::Progress(1, 2),
        Widget::Button("Advance", 1),
        Widget::Button("Reset", 2),
    ];
    assert_eq!(press(&view, 1), Some(2));
    assert_eq!(press(&view, 2), None);
    let mut rows = 0;
    render(&view, |data| {
        if rows == 12 {
            assert_eq!(&data[282..284], &[7, 255]);
            assert_ne!(&data[284..286], &[7, 255]);
        }
        rows += ROWS;
    });
    assert_eq!(rows, HEIGHT);
}
