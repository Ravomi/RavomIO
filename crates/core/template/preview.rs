#[path = "../src/model.rs"]
mod model;
mod sim;
#[path = "../src/view.rs"]
mod view;
use ravomio_host::{OsPal, OsWindowConfig, run_window};
use ravomio_ui::{InputTracker, Pal};
use std::time::Instant;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let simulate = args.next().as_deref() == Some("--sim");
    let speed = args
        .next()
        .and_then(|s| s.parse().ok())
        .filter(|s| (1..=100).contains(s))
        .unwrap_or(1);
    let mut app = sim::Simulator::new(speed);
    let height = if simulate { 304 } else { 240 };
    let mut tracker = InputTracker::new();
    tracker.sync_focusable_count(if simulate { 5 } else { 2 });
    let config = OsWindowConfig {
        title: if simulate {
            format!("RavomIO Simulator / {speed}x")
        } else {
            "RavomIO Dashboard".into()
        },
        window_width: 568,
        window_height: height as u32 * 2,
        ..Default::default()
    };
    run_window(
        config,
        OsPal::new(284, height),
        |_, _, _| {},
        move |pal, ctx| {
            let input = tracker.poll_frame(pal).unwrap();
            if input.quit_requested {
                ctx.request_exit();
                return;
            }
            pal.display().clear_dirty_overlay();
            if simulate {
                app.update(Instant::now());
            }
            if let Some(action) = view::render(&app.counter, pal.display(), input).unwrap() {
                view::apply(&mut app.counter, action);
            }
            if simulate {
                app.controls(pal.display(), input);
            }
        },
    )
}
