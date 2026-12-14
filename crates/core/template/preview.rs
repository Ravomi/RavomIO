#[path = "../src/model.rs"]
mod model;
mod sim;
#[path = "../src/view.rs"]
mod view;
use ravomio_ui::Widget;

fn desktop(ui: &mut Ui<'_>, counter: &mut Counter) {
    for widget in view::dashboard(counter) {
        match widget {
            Widget::Heading(text) => {
                ui.heading(text);
            }
            Widget::Progress(n, max) => {
                ui.text(format_args!("Progress: {n} / {max}"));
                ui.progress(f64::from(n.min(max)) / f64::from(max.max(1)))
                    .w(300);
            }
            Widget::Button(label, action) => {
                if ui.button(label).clicked() {
                    view::apply(counter, action);
                    ui.request_repaint();
                }
            }
        }
    }
}
use cpui::{App, Options, Ui};
use model::Counter;

impl App for Counter {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().p(28).gap(16).children(|ui| {
            ui.text("RavomIO   /   ESP32-C3   /   Desktop preview")
                .muted();
            desktop(ui, self);
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--sim") {
        let speed = args
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|s| (1..=100).contains(s))
            .unwrap_or(1);
        return cpui::run(
            Options::new("RavomIO Simulator"),
            sim::Simulator::new(speed),
        );
    }
    cpui::run(Options::new("RavomIO Dashboard"), Counter::default())
}
