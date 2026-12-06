use crate::{inspector::settings::panel, theme};
use gpui::{
    AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};
use mkit::checkbox::{ChangeRequested, Checkbox};
use mkit::tooltip::Tooltip;
use trgb_core::config::Headers;

const LABELS: [&str; 5] = ["JRAINBOW1", "JRAINBOW2", "JRGB1", "JRGB2", "On-board LEDs"];
const REQUIRED: &str = "At least one header or the on-board LEDs must stay enabled.";

fn values(headers: &Headers) -> [bool; 5] {
    [
        headers.jrainbow1,
        headers.jrainbow2,
        headers.jrgb1,
        headers.jrgb2,
        headers.onboard,
    ]
}

#[derive(Clone, Copy)]
pub struct Edit(usize, bool);
impl Edit {
    pub fn apply(self, headers: &mut Headers) -> bool {
        let Edit(index, on) = self;
        let shape = values(headers);
        if index >= shape.len()
            || shape[index] == on
            || (!on && shape.into_iter().filter(|&v| v).count() <= 1)
        {
            return false;
        }
        let options = [
            &mut headers.jrainbow1,
            &mut headers.jrainbow2,
            &mut headers.jrgb1,
            &mut headers.jrgb2,
            &mut headers.onboard,
        ];
        *options[index] = on;
        true
    }
}

pub struct HeaderPanel {
    checks: [Entity<Checkbox>; 5],
    checked: [bool; 5],
    blocked: [bool; 5],
}
impl EventEmitter<Edit> for HeaderPanel {}

fn checkbox(
    index: usize,
    checked: bool,
    blocked: bool,
    cx: &mut Context<HeaderPanel>,
) -> Entity<Checkbox> {
    let view = cx.new(|_| Checkbox::controlled(LABELS[index], checked).disabled(blocked));
    cx.subscribe(&view, move |_, _, event: &ChangeRequested, cx| {
        cx.emit(Edit(index, event.0))
    })
    .detach();
    view
}
fn blocked(checked: [bool; 5]) -> [bool; 5] {
    if checked.into_iter().filter(|&v| v).count() == 1 {
        checked
    } else {
        [false; 5]
    }
}

impl HeaderPanel {
    pub fn new(headers: &Headers, cx: &mut Context<Self>) -> Self {
        let checked = values(headers);
        let blocked = blocked(checked);
        let checks = std::array::from_fn(|i| checkbox(i, checked[i], blocked[i], cx));
        Self {
            checks,
            checked,
            blocked,
        }
    }
    pub fn sync(&mut self, headers: &Headers, cx: &mut Context<Self>) {
        let checked = values(headers);
        if checked == self.checked {
            return;
        }
        let blocked = blocked(checked);
        for i in 0..checked.len() {
            if self.blocked[i] != blocked[i] {
                self.checks[i] = checkbox(i, checked[i], blocked[i], cx);
            } else if self.checked[i] != checked[i] {
                self.checks[i].update(cx, |field, cx| field.set_checked(checked[i], cx));
            }
        }
        self.checked = checked;
        self.blocked = blocked;
        cx.notify();
    }
}
impl Render for HeaderPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        panel(p, "HEADERS").children(self.checks.chunks(2).enumerate().map(|(row, checks)| {
            div()
                .flex()
                .gap(px(6.0))
                .children(checks.iter().enumerate().map(|(column, check)| {
                    div().flex_1().min_w_0().child(
                        Tooltip::new(REQUIRED, check.clone())
                            .disabled(!self.blocked[2 * row + column]),
                    )
                }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cannot_uncheck_the_final_output() {
        let mut headers = Headers::default();
        for index in 0..4 {
            assert!(Edit(index, false).apply(&mut headers));
        }
        assert_eq!(
            blocked(values(&headers)),
            [false, false, false, false, true]
        );
        assert!(!Edit(4, false).apply(&mut headers));
        assert!(Edit(1, true).apply(&mut headers));
        assert!(Edit(4, false).apply(&mut headers));
    }
}
