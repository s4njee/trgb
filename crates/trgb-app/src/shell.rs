use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px, rgb};

pub struct Shell;

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x101214))
            .text_color(rgb(0xe8eaed))
            .p(px(20.0))
            .gap(px(6.0))
            .child(div().text_size(px(14.0)).child("Temperature curve"))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(0x9aa0a7))
                    .child("Shape how motherboard lighting responds to CPU temperature."),
            )
    }
}
