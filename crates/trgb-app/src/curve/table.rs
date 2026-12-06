use gpui::{
    AppContext, Context, Div, Entity, EventEmitter, Focusable, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::scrubbable_number_field::{ScrubbableNumberField, ValueCommitted};
use trgb_core::colour::{heat_to_hue, heat_to_rgb, hue_to_heat};
use trgb_core::config::{Curve, MIN_POINTS, Point, ValidationProblem};

use crate::assets::MONO;
use crate::curve::plot::{Edit, led};
use crate::theme::{self, Palette};

struct CellEditor {
    row: usize,
    axis: Axis,
    field: Entity<ScrubbableNumberField>,
    _subscription: Subscription,
    focus_requested: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Temperature,
    Hue,
}

pub struct PointsTable {
    curve: Curve,
    editor: Option<CellEditor>,
    errors: Vec<ValidationProblem>,
}
impl EventEmitter<Edit> for PointsTable {}

impl PointsTable {
    pub fn new(curve: Curve) -> Self {
        Self {
            curve,
            editor: None,
            errors: Vec::new(),
        }
    }

    pub fn sync(&mut self, curve: &Curve, problems: &[ValidationProblem], cx: &mut Context<Self>) {
        let errors = problems
            .iter()
            .filter(|problem| problem.field.starts_with("curve.points"))
            .cloned()
            .collect::<Vec<_>>();
        if self.errors != errors {
            self.errors = errors;
            cx.notify();
        }

        if self.curve != *curve {
            self.curve = curve.clone();
            self.editor = None;
            cx.notify();
        }
    }

    fn begin(&mut self, row: usize, axis: Axis, cx: &mut Context<Self>) {
        let Some(point) = self.curve.points.get(row).copied() else {
            return;
        };
        let (label, value, min, max, step) = match axis {
            Axis::Temperature => ("temperature", point.tctl_c, 30.0, 100.0, 0.5),
            Axis::Hue => ("hue", heat_to_hue(point.heat), 0.0, 120.0, 1.0),
        };
        let field = cx.new(|_| {
            ScrubbableNumberField::new(value)
                .label(format!("Point {} {label}", row + 1))
                .bounds(Some(min), Some(max))
                .step(step)
        });
        let subscription = cx.subscribe(&field, move |table, _, event: &ValueCommitted, cx| {
            let Some(p) = table.curve.points.get(row) else {
                return;
            };
            let (t, h) = match axis {
                Axis::Temperature => (event.value, p.heat),
                Axis::Hue => (p.tctl_c, hue_to_heat(event.value)),
            };
            cx.emit(Edit::Move(row, t, h));
            table.editor = None;
            cx.notify();
        });
        self.editor = Some(CellEditor {
            row,
            axis,
            field,
            _subscription: subscription,
            focus_requested: true,
        });
        cx.notify();
    }

    fn number(
        &self,
        row: usize,
        axis: Axis,
        p: Point,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = if axis == Axis::Temperature {
            105.0
        } else {
            92.0
        };
        let host = div()
            .w(px(width))
            .flex_none()
            .text_right()
            .font_family(MONO);
        if let Some(editor) = &self.editor
            && editor.row == row
            && editor.axis == axis
        {
            return host.child(editor.field.clone());
        }
        let view = cx.weak_entity();
        let (text, label) = match axis {
            Axis::Temperature => (format!("{:.1} °C", p.tctl_c), "temperature"),
            Axis::Hue => (format!("{:.0}°", heat_to_hue(p.heat)), "hue"),
        };
        host.child(
            div()
                .id((label, row))
                .text_color(palette.text_primary)
                .role(Role::Button)
                .aria_label(format!("Edit point {} {label}, {text}", row + 1))
                .aria_description("Double-click or press Enter to edit")
                .tab_index(0)
                .focus(|style| style.border_2().border_color(palette.focus_ring))
                .on_mouse_down(MouseButton::Left, {
                    let view = view.clone();
                    move |event, _, cx| {
                        if event.click_count == 2 {
                            let _ = view.update(cx, |this, cx| this.begin(row, axis, cx));
                            cx.stop_propagation();
                        }
                    }
                })
                .on_key_down(move |event, _, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        let _ = view.update(cx, |this, cx| this.begin(row, axis, cx));
                        cx.stop_propagation();
                    }
                })
                .child(text),
        )
    }
}

pub fn colour_name(heat: f64) -> &'static str {
    let hue = heat_to_hue(heat);
    if hue >= 105.0 {
        "Green"
    } else if hue >= 75.0 {
        "Lime"
    } else if hue >= 45.0 {
        "Yellow"
    } else if hue >= 15.0 {
        "Orange"
    } else {
        "Red"
    }
}

pub fn hex(rgb: [u8; 3]) -> String {
    let [r, g, b] = rgb;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn cell(width: f32, label: &str, right: bool) -> Div {
    let div = div().w(px(width)).flex_none();
    let div = if right { div.text_right() } else { div };
    div.child(label.to_owned())
}

fn row() -> Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .gap(px(12.0))
        .px(px(10.0))
}

impl Render for PointsTable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = &mut self.editor
            && std::mem::take(&mut editor.focus_requested)
        {
            let field = editor.field.clone();
            window
                .on_next_frame(move |window, cx| field.read(cx).focus_handle(cx).focus(window, cx));
        }

        let p = theme::palette(cx);
        let header = row()
            .h(px(28.0))
            .bg(p.bg_chrome)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_muted)
            .child(cell(55.0, "POINT", false))
            .child(cell(105.0, "TCTL", true))
            .child(cell(92.0, "HUE", true))
            .child(div().flex_1().min_w_0().child("LED COLOUR"))
            .child(cell(84.0, "HEX", true))
            .child(cell(64.0, "", false));
        let mut body = div()
            .w_full()
            .border_1()
            .border_color(p.border_default)
            .rounded(px(4.0))
            .overflow_hidden()
            .text_size(px(12.0))
            .child(header);
        let view = cx.weak_entity();
        let points = self.curve.points.clone();
        let min = points.len() <= MIN_POINTS;
        for (i, point) in points.into_iter().enumerate() {
            let color = heat_to_rgb(point.heat);
            let view = view.clone();
            let active = self.editor.as_ref().is_some_and(|editor| editor.row == i);
            body = body.child(
                row()
                    .h(px(if active { 32.0 } else { 26.0 }))
                    .bg(if i % 2 == 0 { p.bg_panel } else { p.bg_row_alt })
                    .text_color(p.text_secondary)
                    .child(cell(55.0, &(i + 1).to_string(), false))
                    .child(self.number(i, Axis::Temperature, point, p, cx))
                    .child(self.number(i, Axis::Hue, point, p, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .size(px(10.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(led(color)),
                            )
                            .child(colour_name(point.heat)),
                    )
                    .child(cell(84.0, &hex(color), true).font_family(MONO))
                    .child(
                        div().w(px(64.0)).flex_none().flex().justify_end().child(
                            Button::new("Remove")
                                .id(110 + i)
                                .size(Size::Small)
                                .variant(Variant::Ghost)
                                .disabled(min)
                                .aria_label(format!("Remove point {}", i + 1))
                                .on_activate(move |_, cx| {
                                    let _ = view.update(cx, |_, cx| cx.emit(Edit::Remove(i)));
                                }),
                        ),
                    ),
            );
        }
        body = body.children(self.errors.iter().map(|problem| {
            div()
                .px(px(10.0))
                .py(px(2.0))
                .text_size(px(11.0))
                .text_color(p.status_error)
                .child(format!("{} · {}", problem.field, problem.message))
        }));
        let footer = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(11.0))
            .text_color(p.text_muted)
            .child(
                Button::new("Add point")
                    .id(109)
                    .variant(Variant::Outline)
                    .size(Size::Small)
                    .disabled(!self.curve.can_insert_midpoint())
                    .on_activate(move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.emit(Edit::Add));
                    }),
            )
            .child("Up to 8 points · keep at least 1 °C between points");
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn displayed_colour_has_text_and_exact_rgb() {
        assert_eq!(
            [0.0, 0.25, 0.5, 0.75, 1.0].map(colour_name),
            ["Green", "Lime", "Yellow", "Orange", "Red"]
        );
        assert_eq!(hex(heat_to_rgb(0.5)), "#FFFF00");
    }
}
