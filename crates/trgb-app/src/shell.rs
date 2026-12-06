use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::theme;

pub struct Shell;

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg_app)
            .text_color(p.text_primary)
            .p(px(20.0))
            .gap(px(6.0))
            .child(div().text_size(px(14.0)).child("Temperature curve"))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.text_muted)
                    .child("Shape how motherboard lighting responds to CPU temperature."),
            )
    }
}
