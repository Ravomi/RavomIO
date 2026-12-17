use crate::model::Counter;
use ravomio_ui::{
    DamageList, DisplaySink, FixedText, FrameInput, IRect, Rgb565, Style, Theme, Ui, render_strips,
};

#[derive(Clone, Copy)]
pub enum Action {
    Advance,
    Reset,
}
pub const KEYS: [Action; 2] = [Action::Advance, Action::Reset];

pub fn apply(counter: &mut Counter, action: Action) {
    match action {
        Action::Advance => counter.advance(),
        Action::Reset => counter.reset(),
    }
}

// Drawing runs once per strip. Return the action so callers apply it only once per frame.
pub fn render<S: DisplaySink<Rgb565>>(
    counter: &Counter,
    sink: &mut S,
    input: FrameInput,
) -> Result<Option<Action>, S::Error> {
    let screen = IRect::new(0, 0, 284, 240);
    let mut damage = DamageList::<1>::with_bounds(screen);
    damage.push(screen);
    let mut pixels = [Rgb565::BLACK; 284 * 4];
    let mut action = None;
    let mut text = FixedText::<32>::new();
    text.push_str("Progress: ")
        .push_u32(counter.value().into())
        .push_str(" / ")
        .push_u32(Counter::MAX.into());
    render_strips(&damage, Theme::DARK.bg, &mut pixels, sink, |canvas| {
        let mut ui = Ui::new(canvas, screen, Theme::DARK, input.ui).with_focus(input.focus_index);
        ui.col(Style::column().p(18).gap(14).w(284).h(240), |ui| {
            ui.heading("RavomIO Dashboard");
            ui.label(text.as_str());
            ui.progress(248, 12, counter.value() * (100 / Counter::MAX));
            for (label, key) in ["Advance", "Reset"].into_iter().zip(KEYS) {
                if ui.button(label, Style::new().w(248).h(36)).clicked() {
                    action = Some(key);
                }
            }
        });
    })?;
    Ok(action)
}
