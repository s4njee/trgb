use gpui::StatefulInteractiveElement;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Task, Window, div, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::segmented_control::SegmentedControl;
use trgb_core::config::Config;
use trgb_core::engine::Engine;
use trgb_core::protocol::{Event, Status};

use crate::{
    curve::plot::{Edit, Layout, PlotData, TempCurve},
    curve::table::PointsTable,
    daemon::{self, Update},
    document::Document,
    status_bar::{self, LinkState},
    theme, toolbar,
};

pub struct Shell {
    presets: Entity<SegmentedControl>,
    plot: Entity<TempCurve>,
    table: Entity<PointsTable>,
    status: Option<Status>,
    config_path: String,
    document: Document,
    history: VecDeque<f64>,
    history_updated: Option<Instant>,
    watcher: Option<Task<()>>,
    starting: bool,
    start_error: Option<String>,
    _start_job: Option<Task<()>>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = Config::default_path().ok();
        let config_path = path
            .as_ref()
            .map_or("—".into(), |path| path.display().to_string());
        let config = path
            .as_ref()
            .and_then(|path| Config::load(path).ok())
            .unwrap_or_default();
        let mut shell = Self {
            presets: cx.new(|_| toolbar::preset_control(config.curve.preset)),
            plot: {
                let data = plot_data(860.0, &config, None, theme::palette(cx));
                cx.new(|cx| TempCurve::new(data, cx))
            },
            table: cx.new(|_| PointsTable::new(config.curve.clone())),
            status: None,
            config_path,
            document: Document::new(config),
            history: VecDeque::with_capacity(60),
            history_updated: None,
            watcher: None,
            starting: false,
            start_error: None,
            _start_job: None,
        };
        cx.subscribe(&shell.plot, |shell, _, edit, cx| {
            shell.apply_curve_edit(*edit, cx)
        })
        .detach();
        cx.subscribe(&shell.table, |shell, _, edit, cx| {
            shell.apply_curve_edit(*edit, cx)
        })
        .detach();
        cx.observe_window_visibility(window, |shell, visibility, _, cx| {
            shell.watch_while_visible(visibility.is_visible(), cx);
        })
        .detach();
        shell.watch_while_visible(window.is_visible(), cx);
        shell
    }

    fn apply_curve_edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        match edit {
            Edit::BeginDrag => self.document.begin_curve_gesture(),
            Edit::EndDrag => self.document.end_curve_gesture(),
            Edit::Remove(i) => {
                if self.document.edit_curve(|curve| {
                    curve.remove(i);
                }) {
                    self.sync_preset(cx);
                    cx.notify();
                }
            }
            Edit::Add => {
                if self.document.edit_curve(|curve| {
                    curve.insert_midpoint();
                }) {
                    self.sync_preset(cx);
                    cx.notify();
                }
            }
            Edit::Move(i, t, h) => {
                if self.document.edit_curve(|curve| {
                    curve.move_point(i, t, h);
                }) {
                    self.sync_preset(cx);
                    cx.notify();
                }
            }
        }
    }

    fn sync_preset(&self, cx: &mut Context<Self>) {
        let value = toolbar::preset_value(self.document.edited.curve.preset);
        self.presets.update(cx, |presets, cx| {
            if presets.value() != Some(value) {
                presets.set_value(Some(value.to_owned()), cx);
            }
        });
    }

    fn watch_while_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !visible {
            self.watcher = None;
            return;
        }
        if self.watcher.is_some() {
            return;
        }
        let Ok(path) = daemon::socket_path() else {
            return;
        };
        let (tx, events) = async_channel::bounded(8);
        let executor = cx.background_executor().clone();
        let reader = executor.spawn(daemon::watch(path, tx, executor.clone()));
        self.watcher = Some(cx.spawn(async move |view, cx| {
            let _reader = reader;
            while let Ok(update) = events.recv().await {
                if view
                    .update(cx, |shell, cx| shell.update_from_daemon(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn update_from_daemon(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Event(Event::Status(status)) => {
                let now = Instant::now();
                if let Some(sample) = status.tctl
                    && self
                        .history_updated
                        .is_none_or(|last| now - last >= Duration::from_secs(1))
                {
                    if self.history.len() >= 60 {
                        self.history.pop_front();
                    }
                    self.history.push_back(sample);
                    self.history_updated = Some(now);
                }
                self.start_error = None;
                self.status = Some(status);
            }
            Update::Event(Event::History { mut tctl }) => {
                self.history = tctl.split_off(tctl.len().saturating_sub(60)).into();
                self.history_updated = Some(Instant::now());
            }
            Update::Event(Event::Config { config, path, .. }) => {
                self.document.receive_active(config);
                self.sync_preset(cx);
                self.config_path = path;
            }
            Update::Disconnected => {
                let had_status = self.status.take().is_some();
                let had_config = std::mem::replace(&mut self.document.daemon_confirmed, false);
                let had_history = !self.history.is_empty();
                self.history.clear();
                self.history_updated = None;
                if !had_status && !had_config && !had_history {
                    return;
                }
            }
        }
        cx.notify();
    }

    fn start_daemon(&mut self, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        self.start_error = None;
        self.starting = true;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async { daemon::start_user_service() });
        self._start_job = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |shell, cx| {
                shell.starting = false;
                shell.start_error = result.err();
                cx.notify();
            });
        }));
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette(cx);
        let link = LinkState::from_status(self.status.as_ref());
        let tctl = self
            .status
            .as_ref()
            .and_then(|status| status.tctl)
            .map_or_else(
                || "—".to_owned(),
                |temperature| format!("{temperature:.1} °C"),
            );
        let note = self.start_error.as_deref().unwrap_or_else(|| {
            if self.document.dirty() {
                "Unsaved changes"
            } else if self.document.daemon_confirmed {
                "Saved · matches daemon"
            } else {
                "No changes"
            }
        });
        let start_daemon = (link == LinkState::Offline).then(|| {
            let view = cx.weak_entity();
            Button::new(if self.starting {
                "Starting…"
            } else {
                "Start daemon"
            })
            .id(3)
            .variant(Variant::Ghost)
            .size(Size::Small)
            .disabled(self.starting)
            .on_activate(move |_, cx| {
                let _ = view.update(cx, |shell, cx| shell.start_daemon(cx));
            })
        });
        let width = f32::from(window.viewport_size().width);
        let inspector_width = (width - 680.0).clamp(280.0, 340.0);
        let plot_width = width - inspector_width - 40.0;
        let plot_height = Layout::new(plot_width).height;
        let data = plot_data(
            plot_width,
            &self.document.edited,
            self.status.as_ref(),
            palette,
        );
        self.plot.update(cx, |plot, cx| plot.sync(data, cx));
        self.table
            .update(cx, |table, cx| table.sync(&self.document.edited.curve, cx));
        let plot_style = div()
            .w_full()
            .h(px(plot_height))
            .flex_none()
            .style()
            .clone();
        let editor = div()
            .id("curve-editor")
            .overflow_y_scroll()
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
            )
            .child(self.plot.clone().cached(plot_style))
            .child(self.table.clone());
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
                    .child(tctl),
            );

        div()
            .size_full()
            .on_key_down(|event, window, cx| {
                let key = &event.keystroke;
                if key.key == "tab"
                    && !key.modifiers.control
                    && !key.modifiers.alt
                    && !key.modifiers.platform
                {
                    if key.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                }
            })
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
                note,
                start_daemon,
            ))
    }
}

fn plot_data(
    width: f32,
    config: &Config,
    status: Option<&Status>,
    palette: theme::Palette,
) -> PlotData {
    let marker = status
        .and_then(|s| s.tctl)
        .map(|t| (t, Engine::colour_at(&config.curve, t)));
    PlotData {
        width,
        curve: config.curve.clone(),
        marker,
        palette,
        thresholds: config
            .alarm
            .enabled
            .then_some((config.alarm.flash_at_c, config.alarm.clear_below_c)),
    }
}
