use crate::model::Counter;
use ravomio_host::OsFramebuffer;
use ravomio_ui::{DisplaySink, FrameInput, IRect, StripBuffer, Style, Theme, Ui};
use std::time::{Duration, Instant};

pub struct Simulator {
    pub counter: Counter,
    elapsed: Duration,
    last: Instant,
    speed: u32,
    running: bool,
}

impl Simulator {
    pub fn new(speed: u32) -> Self {
        Self {
            counter: Counter::default(),
            elapsed: Duration::ZERO,
            last: Instant::now(),
            speed,
            running: true,
        }
    }

    fn advance(&mut self, delta: Duration) {
        let before = self.elapsed.as_secs();
        self.elapsed = self.elapsed.saturating_add(delta);
        // This dashboard repeats every MAX + 1 ticks, even after host sleep.
        let ticks = (self.elapsed.as_secs() - before) % (u64::from(Counter::MAX) + 1);
        for _ in 0..ticks {
            self.counter.advance();
        }
    }

    pub fn update(&mut self, now: Instant) {
        let delta = now.saturating_duration_since(self.last);
        self.last = now;
        if self.running {
            self.advance(delta.saturating_mul(self.speed));
        }
    }

    fn step(&mut self) {
        self.running = false;
        self.advance(Duration::from_secs(1));
    }

    fn reset(&mut self) {
        self.running = false;
        self.elapsed = Duration::ZERO;
        self.counter.reset();
    }
    pub fn controls(&mut self, sink: &mut OsFramebuffer, input: FrameInput) {
        let rect = IRect::new(0, 240, 284, 64);
        let mut pixels = [Theme::DARK.surface.to_rgb565(); 284 * 64];
        let mut canvas = StripBuffer::new(rect, &mut pixels).unwrap();
        let mut ui = Ui::new(&mut canvas, rect, Theme::DARK, input.ui)
            .with_focus(input.focus_index.wrapping_sub(2));
        ui.label(&format!("Virtual time: {} s", self.elapsed.as_secs()));
        ui.row(Style::row().gap(6).w(284).h(36), |ui| {
            let style = Style::new().w(88).h(30);
            if ui
                .button(if self.running { "Pause" } else { "Resume" }, style)
                .clicked()
            {
                self.running = !self.running;
            }
            if ui.button("Step +1s", style).clicked() {
                self.step();
            }
            if ui.button("Reset clock", style).clicked() {
                self.reset();
            }
        });
        sink.flush(rect, &pixels).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_time() {
        let mut sim = Simulator::new(4);
        let start = sim.last;
        sim.update(start + Duration::from_millis(249));
        assert_eq!(sim.counter.value(), 0);
        sim.update(start + Duration::from_millis(250));
        assert_eq!(sim.counter.value(), 1);
        sim.step();
        sim.update(start + Duration::from_secs(100));
        assert_eq!((sim.elapsed.as_secs(), sim.counter.value()), (2, 2));
        sim.running = true;
        sim.update(start + Duration::from_secs(103));
        assert_eq!((sim.elapsed.as_secs(), sim.counter.value()), (14, 3));
        sim.reset();
        assert_eq!((sim.elapsed, sim.counter.value()), (Duration::ZERO, 0));
        assert!(!sim.running);
    }
}
