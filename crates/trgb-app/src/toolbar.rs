use gpui::{Div, Entity, FontWeight, ParentElement, Styled, div, px};
use mkit::button::{Button, Variant};
use mkit::segmented_control::{Item, SegmentedControl};
use trgb_core::config::Preset;

use crate::status_bar::LinkState;
use crate::theme::Palette;

pub fn preset_value(preset: Preset) -> &'static str {
    match preset {
        Preset::Quiet => "quiet",
        Preset::Balanced => "balanced",
        Preset::Aggressive => "aggressive",
        Preset::Custom => "custom",
    }
}

pub fn preset_control(preset: Preset) -> SegmentedControl {
    SegmentedControl::controlled(
        "Temperature curve preset",
        vec![
            Item::new("quiet", "Quiet"),
            Item::new("balanced", "Balanced"),
            Item::new("aggressive", "Aggressive"),
            Item::new("custom", "Custom").disabled(true),
        ],
        Some(preset_value(preset).to_owned()),
    )
    .disabled(true)
}

pub fn render(palette: Palette, link: LinkState<'_>, presets: Entity<SegmentedControl>) -> Div {
    let mark = div()
        .size(px(12.0))
        .flex_none()
        .border_2()
        .border_color(palette.accent)
        .rounded(px(2.0));
    let left = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .flex_none()
                .child(mark)
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("trgb"),
                ),
        )
        .child(link.indicator(palette));
    let actions = div()
        .flex_1()
        .min_w_0()
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.0))
        .child(
            Button::new("Revert")
                .id(1)
                .variant(Variant::Outline)
                .disabled(true),
        )
        .child(Button::new("Apply to daemon").id(2).disabled(true));

    div()
        .h(px(52.0))
        .flex_none()
        .flex()
        .items_center()
        .px(px(16.0))
        .gap(px(12.0))
        .bg(palette.bg_toolbar)
        .border_b_1()
        .border_color(palette.border_default)
        .child(left)
        .child(div().flex_none().child(presets))
        .child(actions)
}
