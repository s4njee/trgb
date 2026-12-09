use gpui::{Div, ParentElement, Rgba, Styled, div, px};
use mkit::button::Button;
use trgb_core::protocol::Status;

use crate::assets::MONO;
use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState<'a> {
    Connected(&'a str),
    ControllerLost,
    Offline,
}

impl<'a> LinkState<'a> {
    pub fn from_status(status: Option<&'a Status>) -> Self {
        match status {
            None => Self::Offline,
            Some(status) => status
                .device
                .as_deref()
                .map_or(Self::ControllerLost, Self::Connected),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Connected(device) => format!("MSI Mystic Light · {device}"),
            Self::ControllerLost => "Controller not found".into(),
            Self::Offline => "Daemon not running".into(),
        }
    }

    fn dot(self, palette: Palette) -> Rgba {
        match self {
            Self::Connected(_) => palette.status_ok,
            Self::ControllerLost => palette.status_warn,
            Self::Offline => palette.status_offline,
        }
    }

    pub fn indicator(self, palette: Palette) -> Div {
        div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(6.0))
            .text_size(px(11.0))
            .text_color(palette.text_muted)
            .child(
                div()
                    .flex_none()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(self.dot(palette)),
            )
            .child(div().truncate().child(self.label()))
    }
}

pub fn render(
    palette: Palette,
    link: LinkState<'_>,
    rate: Option<f64>,
    path: &str,
    note: &str,
    start_daemon: Option<Button>,
) -> Div {
    let writes = rate.map_or_else(
        || "— writes/s".to_owned(),
        |rate| format!("{rate:.1} writes/s"),
    );
    div()
        .h(px(26.0))
        .flex_none()
        .flex()
        .items_center()
        .px(px(12.0))
        .gap(px(12.0))
        .bg(palette.bg_chrome)
        .border_t_1()
        .border_color(palette.border_default)
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(div().flex_none().child(link.indicator(palette)))
        .children(start_daemon)
        .child(div().flex_none().font_family(MONO).child(writes))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO)
                .child(path.to_owned()),
        )
        .child(div().max_w(px(340.0)).truncate().child(note.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_and_names_all_three_link_states() {
        let mut status = Status {
            tctl: None,
            smooth: None,
            cpu_usage_pct: None,
            rgb: None,
            effect: None,
            writes_per_s: 0.0,
            device: None,
            config_ok: true,
            config_revision: 0,
        };
        assert_eq!(LinkState::from_status(None).label(), "Daemon not running");
        assert_eq!(
            LinkState::from_status(Some(&status)).label(),
            "Controller not found"
        );
        status.device = Some("hidraw3".into());
        assert_eq!(
            LinkState::from_status(Some(&status)).label(),
            "MSI Mystic Light · hidraw3"
        );
    }
}
