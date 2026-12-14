use crate::model::Counter;
use ravomio_ui::Widget;

#[derive(Clone, Copy)]
pub enum Action {
    Advance,
    Reset,
}

pub fn dashboard(counter: &Counter) -> [Widget<'static, Action>; 4] {
    [
        Widget::Heading("RavomIO Dashboard"),
        Widget::Progress(counter.value(), Counter::MAX),
        Widget::Button("Advance", Action::Advance),
        Widget::Button("Reset", Action::Reset),
    ]
}

pub fn apply(counter: &mut Counter, action: Action) {
    match action {
        Action::Advance => counter.advance(),
        Action::Reset => counter.reset(),
    }
}
