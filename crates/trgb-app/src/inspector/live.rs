use std::collections::VecDeque;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, BoxShadow, Div, FontWeight, IntoElement, ParentElement, PathBuilder,
    Styled, canvas, div, point, px,
};
use trgb_core::{engine::Effect, protocol::Status};

use crate::{
    assets::MONO,
    curve::{plot::led, table::hex},
    theme::Palette,
};

pub fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let value = value.strip_prefix('#')?;
    if value.len() != 6 {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

pub fn render(
    p: Palette,
    status: Option<&Status>,
    history: &VecDeque<f64>,
    manual: Option<(f64, [u8; 3])>,
) -> Div {
    let tctl = status
        .and_then(|s| s.tctl)
        .map_or_else(|| "—".into(), |t| format!("{t:.1} °C"));
    let smooth = status
        .and_then(|s| s.smooth)
        .map(|t| format!("Smoothed {t:.1} °C"));
    let actual = status.and_then(|s| s.rgb.as_deref()).and_then(parse_hex);
    let rgb = manual.map(|(_, rgb)| rgb).or(actual);
    let flashing = manual.is_none() && status.is_some_and(|s| s.effect == Some(Effect::Flashing));
    let color = rgb.map_or(p.bg_control, led);
    let swatch = div()
        .flex_none()
        .size(px(56.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(p.border_default)
        .bg(color)
        .shadow(
            rgb.map(|_| BoxShadow {
                color: gpui::Hsla::from(color).opacity(0.30),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(15.0),
                spread_radius: px(0.0),
                inset: false,
            })
            .into_iter()
            .collect::<Vec<_>>(),
        );
    let swatch = if flashing {
        swatch
            .with_animation(
                "alarm-indicator",
                Animation::new(Duration::from_secs(1)).repeat(),
                |swatch, t| swatch.opacity(if t < 0.5 { 1.0 } else { 0.30 }),
            )
            .into_any_element()
    } else {
        swatch.into_any_element()
    };
    let mut info = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .min_w_0()
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child(if flashing {
                    "LIVE · TCTL · FLASHING"
                } else {
                    "LIVE · TCTL"
                }),
        )
        .child(
            div()
                .text_size(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tctl),
        );
    if let Some((temp, rgb)) = manual {
        if let Some(smooth) = smooth {
            info = info.child(
                div()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child(smooth),
            );
        }
        info = info.child(
            div()
                .text_size(px(11.0))
                .text_color(p.accent_ink)
                .font_family(MONO)
                .child(format!("Preview {temp:.1}° · {}", hex(rgb))),
        );
    } else if let Some(smooth) = smooth {
        let line = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.0))
            .text_color(p.text_muted)
            .child(smooth);
        info = info.child(if let Some(rgb) = rgb {
            line.child(div().font_family(MONO).child(format!("· {}", hex(rgb))))
        } else {
            line
        });
    }
    if let Some(usage) = status.and_then(|s| s.cpu_usage_pct) {
        info = info.child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child(format!("CPU usage {usage:.0}%")),
        );
    }
    let samples = if status.is_some() {
        history.iter().copied().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let spark = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            if samples.len() < 2 {
                return;
            }
            let (min, max) = bounds_of_samples(&samples);
            let mut path = PathBuilder::stroke(px(2.0));
            for (i, &sample) in samples.iter().enumerate() {
                let x = (60 - samples.len() + i) as f32 / 59.0;
                let y = ((max - sample) / (max - min)) as f32;
                let pos = bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
                if i == 0 {
                    path.move_to(pos);
                } else {
                    path.line_to(pos);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, p.accent);
            }
        },
    )
    .w_full()
    .h(px(46.0));
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(swatch)
                .child(info),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .border_1()
                .border_color(p.border_default)
                .rounded(px(4.0))
                .bg(p.bg_panel)
                .p(px(10.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child("LAST 60 S"),
                )
                .child(spark),
        )
}

fn bounds_of_samples(samples: &[f64]) -> (f64, f64) {
    let (min, max) = samples
        .iter()
        .copied()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), t| {
            (min.min(t), max.max(t))
        });
    (min - 0.5, max + 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_exact_daemon_hex_and_pads_flat_sparklines() {
        assert_eq!(parse_hex("#A5FF00"), Some([165, 255, 0]));
        assert_eq!(parse_hex("#FFF"), None);
        assert_eq!(bounds_of_samples(&[72.0, 72.0]), (71.5, 72.5));
    }
}
