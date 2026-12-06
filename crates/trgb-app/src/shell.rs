use gpui::{
    AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Window,
    div, px,
};
use mkit::segmented_control::SegmentedControl;
use trgb_core::config::{Config, Preset};
use trgb_core::protocol::Status;

use crate::{
    status_bar::{self, LinkState},
    theme, toolbar,
};

pub struct Shell {
    presets: Entity<SegmentedControl>,
    status: Option<Status>,
    config_path: String,
}

impl Shell {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config_path =
            Config::default_path().map_or("—".into(), |path| path.display().to_string());
        Self {
            presets: cx.new(|_| toolbar::preset_control(Preset::Balanced)),
            status: None,
            config_path,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette(cx);
        let link = LinkState::from_status(self.status.as_ref());
        let width = f32::from(window.viewport_size().width);
        let inspector_width = (width - 680.0).clamp(280.0, 340.0);
        let editor = div()
            .flex_1()
            .min_w_0()
            .px(px(20.0))
            .py(px(16.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Temperature curve"),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child("Shape how motherboard lighting responds to CPU temperature."),
            );
        let inspector = div()
            .flex_none()
            .w(px(inspector_width))
            .bg(palette.bg_row_alt)
            .border_l_1()
            .border_color(palette.border_default)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child("LIVE · TCTL"),
            )
            .child(
                div()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("—"),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.bg_app)
            .text_color(palette.text_primary)
            .font_family(crate::assets::SANS)
            .child(toolbar::render(palette, link, self.presets.clone()))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(editor)
                    .child(inspector),
            )
            .child(status_bar::render(
                palette,
                link,
                self.status.as_ref().map(|status| status.writes_per_s),
                &self.config_path,
                "No changes",
            ))
    }
}
