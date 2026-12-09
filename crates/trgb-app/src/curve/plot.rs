use gpui::{
    BorderStyle, Bounds, Context, CursorStyle, Div, EventEmitter, FontWeight, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PathBuilder, Pixels, Render, Rgba, Styled, Window, canvas, div, fill, point, px, quad, rgb,
    size,
};
use gpui::{FocusHandle, InteractiveElement, Keystroke, Role, StatefulInteractiveElement};
use trgb_core::colour::{MAX_HUE_DEG, PEAK_FULL_C, PEAK_START_C, heat_to_hue, heat_to_rgb};
use trgb_core::config::{Curve, MAX_POINTS, MAX_TEMP_C, MIN_TEMP_C, Point};
use trgb_core::engine::Engine;

use crate::theme::Palette;

const LEFT: f32 = 44.0;
const RIGHT_PAD: f32 = 16.0;
const TOP: f32 = 20.0;
const BOTTOM_PAD: f32 = 40.0;
pub const DEGREES: std::ops::RangeInclusive<i32> = 30..=100;

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
}

impl Layout {
    pub fn new(width: f32) -> Self {
        Self {
            width: width.max(640.0),
            height: (width * 300.0 / 860.0).max(240.0),
        }
    }
    pub fn right(self) -> f32 {
        self.width - RIGHT_PAD
    }
    pub fn bottom(self) -> f32 {
        self.height - BOTTOM_PAD
    }
    pub fn x(self, temp: f64) -> f32 {
        LEFT + (self.right() - LEFT)
            * ((temp.clamp(MIN_TEMP_C, MAX_TEMP_C) - MIN_TEMP_C) / (MAX_TEMP_C - MIN_TEMP_C)) as f32
    }
    pub fn y(self, heat: f64) -> f32 {
        self.bottom() - (self.bottom() - TOP) * heat.clamp(0.0, 1.0) as f32
    }
    pub fn coordinates(self, x: f32, y: f32) -> (f64, f64) {
        let t = f64::from((x - LEFT) / (self.right() - LEFT)).clamp(0.0, 1.0);
        let heat = f64::from((self.bottom() - y) / (self.bottom() - TOP)).clamp(0.0, 1.0);
        (MIN_TEMP_C + (MAX_TEMP_C - MIN_TEMP_C) * t, heat)
    }
    fn strip(self, degree: i32) -> (f32, f32) {
        (
            self.x(f64::from(degree) - 0.5),
            self.x(f64::from(degree) + 0.5),
        )
    }
}

#[derive(Clone, PartialEq)]
pub struct PlotData {
    pub width: f32,
    pub curve: Curve,
    pub indigo_at_limit: bool,
    pub thresholds: Option<(f64, f64)>,
    pub marker: Option<(f64, [u8; 3])>,
    pub palette: Palette,
}

pub struct TempCurve {
    data: PlotData,
    drag: Option<Drag>,
    focus: Vec<FocusHandle>,
}

#[derive(Clone, Copy)]
struct Drag {
    index: usize,
    offset_x: f32,
    offset_y: f32,
}

#[derive(Clone, Copy)]
pub enum Edit {
    BeginDrag,
    Move(usize, f64, f64),
    EndDrag,
    Remove(usize),
    Add,
}

impl EventEmitter<Edit> for TempCurve {}

impl TempCurve {
    pub fn new(data: PlotData, cx: &mut Context<Self>) -> Self {
        let focus = (0..MAX_POINTS)
            .map(|_| cx.focus_handle().tab_index(0).tab_stop(true))
            .collect();
        Self {
            data,
            drag: None,
            focus,
        }
    }

    pub fn sync(&mut self, data: PlotData, cx: &mut Context<Self>) {
        if self.data != data {
            self.data = data;
            cx.notify();
        }
    }

    fn start_drag(
        &mut self,
        l: Layout,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = hit_knob(&self.data.curve, l, x, y) else {
            return false;
        };
        window.focus(&self.focus[drag.index], cx);
        if self.drag.replace(drag).is_none() {
            cx.emit(Edit::BeginDrag);
        }
        cx.notify();
        true
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            cx.emit(Edit::EndDrag);
            cx.notify();
        }
    }
}

fn keyboard_edit(key: &Keystroke, index: usize, point: Point) -> Option<Edit> {
    let m = key.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let (t, h) = if m.shift {
        (5.0, 10.0 / MAX_HUE_DEG)
    } else {
        (0.5, 1.0 / MAX_HUE_DEG)
    };
    Some(match key.key.as_str() {
        "left" => Edit::Move(index, point.tctl_c - t, point.heat),
        "right" => Edit::Move(index, point.tctl_c + t, point.heat),
        "up" => Edit::Move(index, point.tctl_c, point.heat + h),
        "down" => Edit::Move(index, point.tctl_c, point.heat - h),
        "delete" => Edit::Remove(index),
        "+" | "plus" => Edit::Add,
        _ if key.key_char.as_deref() == Some("+") => Edit::Add,
        _ => return None,
    })
}

fn hit_knob(curve: &Curve, l: Layout, x: f32, y: f32) -> Option<Drag> {
    curve
        .points
        .iter()
        .enumerate()
        .filter_map(|(index, knob)| {
            let offset_x = x - l.x(knob.tctl_c);
            let offset_y = y - l.y(knob.heat);
            let distance2 = offset_x * offset_x + offset_y * offset_y;
            (distance2 <= 100.0).then_some((
                distance2,
                Drag {
                    index,
                    offset_x,
                    offset_y,
                },
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, drag)| drag)
}

pub fn led(rgb8: [u8; 3]) -> Rgba {
    let [r, g, b] = rgb8.map(u32::from);
    rgb(r << 16 | g << 8 | b)
}

fn label(x: f32, y: f32, content: String, color: Rgba) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .text_size(px(10.0))
        .text_color(color)
        .font_family(crate::assets::MONO)
        .child(content)
}

impl Render for TempCurve {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let d = self.data.clone();
        let palette = d.palette;
        let l = Layout::new(d.width);
        let thresholds = d.thresholds;
        let marker = d.marker;
        let knobs = d.curve.points.clone();
        let centers: Vec<_> = d
            .curve
            .points
            .iter()
            .map(|knob| (l.x(knob.tctl_c), l.y(knob.heat)))
            .collect();
        let weak = cx.weak_entity();
        let key_view = weak.clone();
        let dragging = self.drag.is_some();
        let mut root = div()
            .relative()
            .size_full()
            .bg(palette.bg_panel)
            .rounded(px(4.0))
            .border_1()
            .border_color(palette.border_default)
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, _| {
                        centers
                            .into_iter()
                            .map(|(x, y)| {
                                let origin = bounds.origin + point(px(x - 10.0), px(y - 10.0));
                                window.insert_hitbox(
                                    Bounds::new(origin, size(px(20.0), px(20.0))),
                                    HitboxBehavior::Normal,
                                )
                            })
                            .collect::<Vec<_>>()
                    },
                    move |bounds, hitboxes, window, _| {
                        paint(l, bounds, &d, window);
                        for hitbox in hitboxes {
                            window.set_cursor_style(CursorStyle::OpenHand, &hitbox);
                        }
                        if dragging {
                            window.set_window_cursor_style(CursorStyle::ClosedHand);
                        }
                        let down = weak.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase.capture()
                                && event.button == MouseButton::Left
                                && bounds.contains(&event.position)
                            {
                                let local = event.position - bounds.origin;
                                if down
                                    .update(cx, |plot, cx| {
                                        plot.start_drag(
                                            l,
                                            f32::from(local.x),
                                            f32::from(local.y),
                                            window,
                                            cx,
                                        )
                                    })
                                    .unwrap_or(false)
                                {
                                    cx.stop_propagation();
                                }
                            }
                        });
                        if dragging {
                            let movement = weak.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if !phase.capture() {
                                    return;
                                }
                                let local = event.position - bounds.origin;
                                let _ = movement.update(cx, |plot, cx| {
                                    if !event.dragging() {
                                        plot.finish_drag(cx);
                                    } else if let Some(drag) = plot.drag {
                                        let (t, h) = l.coordinates(
                                            f32::from(local.x) - drag.offset_x,
                                            f32::from(local.y) - drag.offset_y,
                                        );
                                        cx.emit(Edit::Move(drag.index, t, h));
                                    }
                                });
                            });
                            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                if phase.capture() && event.button == MouseButton::Left {
                                    let _ = weak.update(cx, TempCurve::finish_drag);
                                }
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );

        for degree in (30..=100).step_by(10) {
            root = root.child(label(
                l.x(f64::from(degree)) - 9.0,
                l.bottom() + 4.0,
                format!("{degree}°"),
                palette.text_muted,
            ));
        }
        for (heat, name) in [(0.0, "0"), (0.5, "½"), (1.0, "1")] {
            root = root.child(label(7.0, l.y(heat) - 6.0, name.into(), palette.text_dim));
        }
        if let Some((flash, clear)) = thresholds {
            if (MIN_TEMP_C..=MAX_TEMP_C).contains(&flash) {
                root = root.child(label(
                    (l.x(flash) + 5.0).min(l.width - 98.0),
                    5.0,
                    format!("Flash ≥ {flash} °C"),
                    palette.status_error,
                ));
            }
            if (MIN_TEMP_C..=MAX_TEMP_C).contains(&clear) {
                root = root.child(label(
                    (l.x(clear) - 66.0).max(LEFT),
                    l.bottom() - 15.0,
                    format!("clear < {clear}"),
                    palette.text_muted,
                ));
            }
        }
        if let Some((temp, _)) = marker {
            root = root.child(
                div()
                    .absolute()
                    .left(px((l.x(temp) - 22.0).clamp(LEFT - 8.0, l.width - 54.0)))
                    .top(px(TOP + 5.0))
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .bg(palette.accent)
                    .text_color(palette.text_on_accent)
                    .font_family(crate::assets::MONO)
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(10.0))
                    .child(format!("{temp:.1}°")),
            );
        }
        for (index, knob) in knobs.into_iter().enumerate() {
            let view = key_view.clone();
            root = root.child(div().id(("curve-knob",index)).absolute()
                .left(px(l.x(knob.tctl_c)-10.0)).top(px(l.y(knob.heat)-10.0)).size(px(20.0))
                .rounded_full().track_focus(&self.focus[index]).role(Role::Slider)
                .aria_label(format!("Point {}: {:.1} °C, {:.0}° hue",index+1,knob.tctl_c,heat_to_hue(knob.heat)))
                .aria_description("Left and right adjust temperature. Up and down adjust heat. Shift makes larger steps. Delete removes this point.")
                .aria_numeric_value(knob.tctl_c).aria_min_numeric_value(MIN_TEMP_C).aria_max_numeric_value(MAX_TEMP_C)
                .focus(|style|style.border_2().border_color(palette.focus_ring))
                .on_key_down(move |event,window,cx| {
                    if let Some(edit)=keyboard_edit(&event.keystroke,index,knob) {
                        let _=view.update(cx,|plot,cx| {
                            if matches!(edit,Edit::Remove(i) if i+1==plot.data.curve.points.len() && i>=2) {
                                window.focus(&plot.focus[index-1],cx);
                            }
                            cx.emit(edit);
                        });
                        cx.stop_propagation();
                    }
                }));
        }
        root
    }
}

fn path(window: &mut Window, builder: PathBuilder, color: Rgba) {
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn paint(l: Layout, bounds: Bounds<Pixels>, d: &PlotData, window: &mut Window) {
    let p = d.palette;
    let at = |x, y| bounds.origin + point(px(x), px(y));
    let rect = |x, y, w, h| Bounds::new(at(x, y), size(px(w), px(h)));

    if let Some((flash, _)) = d.thresholds
        && flash < MAX_TEMP_C
    {
        window.paint_quad(fill(
            rect(l.x(flash), TOP, l.right() - l.x(flash), l.bottom() - TOP),
            p.status_error_tint,
        ));
    }

    let mut grid = PathBuilder::stroke(px(1.0));
    for degree in (30..=100).step_by(10) {
        let x = l.x(f64::from(degree));
        grid.move_to(at(x, TOP));
        grid.line_to(at(x, l.bottom()));
    }
    for heat in [0.0, 0.5, 1.0] {
        grid.move_to(at(LEFT, l.y(heat)));
        grid.line_to(at(l.right(), l.y(heat)));
    }
    path(window, grid, p.chart_grid);

    for i in 0..120 {
        let high = f64::from(i + 1) / 120.0;
        let low = f64::from(i) / 120.0;
        window.paint_quad(fill(
            rect(23.0, l.y(high), 6.0, l.y(low) - l.y(high) + 0.15),
            led(heat_to_rgb((high + low) / 2.0)),
        ));
    }
    for degree in DEGREES {
        let (a, b) = l.strip(degree);
        let temp = f64::from(degree);
        let steps = if d.indigo_at_limit && temp + 0.5 > PEAK_START_C && temp - 0.5 < PEAK_FULL_C {
            8
        } else {
            1
        };
        let width = (b - a) / steps as f32;
        for step in 0..steps {
            let sample = temp - 0.5 + (f64::from(step) + 0.5) / f64::from(steps);
            window.paint_quad(fill(
                rect(a + step as f32 * width, l.bottom() + 23.0, width, 8.0),
                led(Engine::colour_at(&d.curve, sample, d.indigo_at_limit)),
            ));
        }
    }

    if let Some((flash, clear)) = d.thresholds {
        for (temp, dash, color) in [
            (flash, [px(5.0), px(4.0)], p.status_error),
            (clear, [px(1.0), px(3.0)], p.text_dim),
        ] {
            if (MIN_TEMP_C..=MAX_TEMP_C).contains(&temp) {
                let mut line = PathBuilder::stroke(px(1.0)).dash_array(&dash);
                line.move_to(at(l.x(temp), TOP));
                line.line_to(at(l.x(temp), l.bottom()));
                path(window, line, color);
            }
        }
    }
    let mut curve = PathBuilder::stroke(px(2.0));
    curve.move_to(at(LEFT, l.y(d.curve.heat_at(MIN_TEMP_C))));
    for knob in &d.curve.points {
        curve.line_to(at(l.x(knob.tctl_c), l.y(knob.heat)));
    }
    curve.line_to(at(l.right(), l.y(d.curve.heat_at(MAX_TEMP_C))));
    path(window, curve, p.text_secondary);

    if let Some((temperature, color)) = d.marker {
        let x = l.x(temperature);
        let mut line = PathBuilder::stroke(px(1.0));
        line.move_to(at(x, TOP));
        line.line_to(at(x, l.bottom()));
        path(window, line, p.accent);
        let y = l.y(d.curve.heat_at(temperature));
        window.paint_quad(quad(
            rect(x - 3.0, y - 3.0, 6.0, 6.0),
            px(3.0),
            led(color),
            px(0.0),
            p.accent,
            BorderStyle::Solid,
        ));
    }
    for knob in &d.curve.points {
        let x = l.x(knob.tctl_c);
        let y = l.y(knob.heat);
        window.paint_quad(quad(
            rect(x - 7.0, y - 7.0, 14.0, 14.0),
            px(7.0),
            led(heat_to_rgb(knob.heat)),
            px(2.0),
            p.text_primary,
            BorderStyle::Solid,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_and_minimum_dimensions_and_coordinate_round_trip() {
        let wide = Layout::new(860.0);
        assert_eq!(
            (
                wide.height,
                wide.x(30.0),
                wide.x(100.0),
                wide.y(1.0),
                wide.y(0.0)
            ),
            (300.0, 44.0, 844.0, 20.0, 260.0)
        );
        let small = Layout::new(640.0);
        assert_eq!(small.height, 240.0);
        for l in [wide, small] {
            let (tc, h) = l.coordinates(l.x(79.5), l.y(0.625));
            assert!((tc - 79.5).abs() < 0.0001 && (h - 0.625).abs() < 0.0001);
        }
    }

    #[test]
    fn one_strip_cell_for_every_integer_degree_and_no_gaps() {
        let l = Layout::new(860.0);
        let cells = DEGREES.map(|t| l.strip(t)).collect::<Vec<_>>();
        assert_eq!(cells.len(), 71);
        assert_eq!(cells[0].0, 44.0);
        assert_eq!(cells[70].1, 844.0);
        assert!(cells.windows(2).all(|pair| pair[0].1 == pair[1].0));
    }

    #[test]
    fn shifted_and_plain_nudges_follow_the_axes() {
        let mut key = Keystroke {
            key: "left".into(),
            ..Default::default()
        };
        let point = Point::new(79.0, 0.5);
        assert!(matches!(
            keyboard_edit(&key, 1, point),
            Some(Edit::Move(1, 78.5, 0.5))
        ));
        key.modifiers.shift = true;
        assert!(matches!(
            keyboard_edit(&key, 1, point),
            Some(Edit::Move(1, 74.0, 0.5))
        ));
        key.key = "=".into();
        key.key_char = Some("+".into());
        assert!(matches!(keyboard_edit(&key, 1, point), Some(Edit::Add)));
    }

    #[test]
    fn hit_test_has_ten_pixel_radius_and_preserves_pointer_offset() {
        let l = Layout::new(860.0);
        let x = l.x(79.0);
        let y = l.y(0.5);
        let curve = Curve::default();
        assert!(hit_knob(&curve, l, x + 8., y + 8.).is_none());
        let drag = hit_knob(&curve, l, x + 6., y - 7.).unwrap();
        assert_eq!((drag.index, drag.offset_x, drag.offset_y), (1, 6., -7.));
    }
}
