use gpui::{
    BorderStyle, Bounds, Context, Div, FontWeight, IntoElement, ParentElement, PathBuilder, Pixels,
    Render, Rgba, Styled, Window, canvas, div, fill, point, px, quad, rgb, size,
};
use trgb_core::colour::heat_to_rgb;
use trgb_core::config::{Curve, MAX_TEMP_C, MIN_TEMP_C};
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
    pub thresholds: Option<(f64, f64)>,
    pub marker: Option<(f64, [u8; 3])>,
    pub palette: Palette,
}

pub struct TempCurve {
    data: PlotData,
}

impl TempCurve {
    pub fn new(data: PlotData) -> Self {
        Self { data }
    }

    pub fn sync(&mut self, data: PlotData, cx: &mut Context<Self>) {
        if self.data != data {
            self.data = data;
            cx.notify();
        }
    }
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
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let d = self.data.clone();
        let palette = d.palette;
        let l = Layout::new(d.width);
        let thresholds = d.thresholds;
        let marker = d.marker;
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
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        paint(l, bounds, &d, window);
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
        window.paint_quad(fill(
            rect(a, l.bottom() + 23.0, b - a, 8.0),
            led(Engine::colour_at(&d.curve, f64::from(degree))),
        ));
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
}
