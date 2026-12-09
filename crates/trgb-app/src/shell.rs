use gpui::StatefulInteractiveElement;
use gpui::{AnyWindowHandle, PromptLevel};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Task, Window, div, px,
};
use mkit::button::{Button, Size, Variant};
use mkit::segmented_control::{SegmentedControl, ValueChanged};
use mkit::slider::{ChangeRequested, Slider};
use mkit::switch::Switch;
use trgb_core::config::{Config, Curve, MAX_TEMP_C, MIN_TEMP_C, Preset};
use trgb_core::engine::Engine;
use trgb_core::protocol::{Event, Status};

use crate::{
    curve::plot::{Edit, Layout, PlotData, TempCurve},
    curve::table::PointsTable,
    daemon::{self, Update},
    document::Document,
    inspector::{headers::HeaderPanel, live, settings::Settings},
    led_preview::{self, Change},
    save::{self, Stamp},
    status_bar::{self, LinkState},
    theme, toolbar,
};

pub struct Shell {
    presets: Entity<SegmentedControl>,
    plot: Entity<TempCurve>,
    table: Entity<PointsTable>,
    settings: Entity<Settings>,
    headers: Entity<HeaderPanel>,
    slider: Entity<Slider>,
    preview_at: Option<f64>,
    preview_switch: Entity<Switch>,
    preview_enabled: bool,
    preview_touched: bool,
    preview_error: Option<String>,
    preview_driver: Option<(led_preview::Input, Task<()>)>,
    closing: bool,
    status: Option<Status>,
    config_path: String,
    config_file: Option<PathBuf>,
    disk_stamp: Option<Stamp>,
    file_changed: bool,
    save_error: Option<String>,
    applying: bool,
    prompting: bool,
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
        let (config, save_error) = match path.as_ref().map(Config::load).transpose() {
            Ok(config) => (config.unwrap_or_default(), None),
            Err(error) => (
                Config::default(),
                Some(format!("Could not read configuration: {error}")),
            ),
        };
        let disk_stamp = path.as_deref().and_then(save::stamp);
        let mut shell = Self {
            presets: cx.new(|_| toolbar::preset_control(config.curve.preset)),
            plot: {
                let data = plot_data(860.0, &config, None, theme::palette(cx));
                cx.new(|cx| TempCurve::new(data, cx))
            },
            headers: cx.new(|cx| HeaderPanel::new(&config.headers, cx)),
            settings: cx.new(|cx| Settings::new(&config, cx)),
            table: cx.new(|_| PointsTable::new(config.curve.clone())),
            slider: cx
                .new(|_| Slider::controlled("Preview at", vec![79.0], MIN_TEMP_C, MAX_TEMP_C, 0.5)),
            preview_at: None,
            preview_switch: cx.new(|_| Switch::controlled("Preview on LEDs", false)),
            preview_enabled: false,
            preview_touched: false,
            preview_error: None,
            preview_driver: None,
            closing: false,
            status: None,
            config_path,
            config_file: path,
            disk_stamp,
            file_changed: false,
            save_error,
            applying: false,
            prompting: false,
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
        cx.subscribe(&shell.presets, |shell, _, event: &ValueChanged, cx| {
            let preset = match event.0.as_deref() {
                Some("quiet") => Preset::Quiet,
                Some("balanced") => Preset::Balanced,
                Some("aggressive") => Preset::Aggressive,
                _ => return,
            };
            if let Some(curve) = Curve::from_preset(preset)
                && shell.document.edit_curve(|current| *current = curve)
            {
                shell.sync_preset(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&shell.slider, |shell, _, event: &ChangeRequested, cx| {
            if let Some(value) = event.0.first().copied() {
                let value = slider_temperature(value);
                if shell.preview_at == Some(value) {
                    return;
                }
                shell.preview_at = Some(value);
                if shell.preview_enabled {
                    shell.send_preview(Change::Show(value), cx);
                }
                shell.sync_slider(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(
            &shell.preview_switch,
            |shell, _, event: &mkit::switch::ChangeRequested, cx| {
                shell.toggle_preview(event.0, cx);
            },
        )
        .detach();
        cx.subscribe(&shell.settings, |shell, _, edit, cx| {
            edit.apply(&mut shell.document.edited);
            cx.notify();
        })
        .detach();
        cx.subscribe(&shell.headers, |shell, _, edit, cx| {
            if edit.apply(&mut shell.document.edited.headers) {
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_visibility(window, |shell, visibility, _, cx| {
            shell.watch_while_visible(visibility.is_visible(), cx);
        })
        .detach();
        cx.observe_window_activation(window, |shell, window, cx| {
            if window.is_window_active() {
                shell.check_disk(cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            view.update(cx, |shell, cx| shell.confirm_close(window, cx))
                .unwrap_or(true)
        });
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

    fn preview_temperature(&self) -> Option<f64> {
        self.preview_at
            .or_else(|| self.status.as_ref().and_then(|status| status.tctl))
            .map(|t| t.clamp(MIN_TEMP_C, MAX_TEMP_C))
    }

    fn sync_slider(&self, cx: &mut Context<Self>) {
        let value = self.preview_temperature().unwrap_or(79.0);
        self.slider.update(cx, |slider, cx| {
            if slider
                .values()
                .first()
                .is_none_or(|old| (old - value).abs() > 0.0049)
            {
                slider.set_value(vec![value], cx);
            }
        });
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
                self.sync_slider(cx);
            }
            Update::Event(Event::History { mut tctl }) => {
                self.history = tctl.split_off(tctl.len().saturating_sub(60)).into();
                self.history_updated = Some(Instant::now());
            }
            Update::Event(Event::Config { config, path, .. }) => {
                self.document.receive_active(config);
                self.sync_preset(cx);
                if self.config_path != path {
                    self.config_file = Some(PathBuf::from(&path));
                    self.disk_stamp = self.config_file.as_deref().and_then(save::stamp);
                }
                self.config_path = path;
            }
            Update::Disconnected => {
                let had_status = self.status.take().is_some();
                let had_config = std::mem::replace(&mut self.document.daemon_confirmed, false);
                let had_history = !self.history.is_empty();
                if self.preview_enabled {
                    self.preview_enabled = false;
                    self.preview_driver = None;
                    self.preview_switch.update(cx, |switch, cx| {
                        switch.set_checked(false);
                        cx.notify();
                    });
                }
                self.history.clear();
                self.history_updated = None;
                self.sync_slider(cx);
                if !had_status && !had_config && !had_history {
                    return;
                }
            }
        }
        cx.notify();
    }

    fn check_disk(&mut self, cx: &mut Context<Self>) {
        if self.applying {
            return;
        }
        let stamp = self.config_file.as_deref().and_then(save::stamp);
        if stamp == self.disk_stamp {
            return;
        }
        self.disk_stamp = stamp;
        if self.document.dirty() {
            self.file_changed = true;
            cx.notify();
        } else {
            self.revert(cx);
        }
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        if self.applying {
            return;
        }
        let Some(path) = &self.config_file else {
            return;
        };
        self.disk_stamp = save::stamp(path);
        match Config::load(path) {
            Ok(config) => {
                self.document.revert(config);
                self.file_changed = false;
                self.save_error = None;
                self.sync_preset(cx);
            }
            Err(error) => self.save_error = Some(format!("Revert failed: {error}")),
        }
        cx.notify();
    }

    fn apply(&mut self, close: Option<AnyWindowHandle>, cx: &mut Context<Self>) {
        if self.applying || !self.document.dirty() {
            return;
        }
        if let Err(problems) = self.document.edited.validate() {
            self.save_error = Some(format!(
                "Not saved · {}",
                problems
                    .iter()
                    .map(|p| p.message)
                    .collect::<Vec<_>>()
                    .join(" · ")
            ));
            cx.notify();
            return;
        }
        let (Some(path), Ok(socket)) = (self.config_file.clone(), daemon::socket_path()) else {
            self.save_error = Some("Could not locate the configuration or daemon socket".into());
            cx.notify();
            return;
        };
        let config = self.document.edited.clone();
        let writing = config.clone();
        self.applying = true;
        self.save_error = None;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { save::apply(&writing, &path, &socket).await });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let should_close = view
                .update(cx, |shell, cx| {
                    shell.applying = false;
                    shell.disk_stamp = shell.config_file.as_deref().and_then(save::stamp);
                    match result {
                        Ok(()) => {
                            shell.document.baseline = config;
                            shell.document.daemon_confirmed = true;
                            shell.file_changed = false;
                        }
                        Err(error) => shell.save_error = Some(error),
                    }
                    cx.notify();
                    shell.save_error.is_none() && !shell.document.dirty()
                })
                .unwrap_or(false);
            if should_close && let Some(close) = close {
                let _ = view.update(cx, |shell, cx| shell.finish_close(close, cx));
            }
        })
        .detach();
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.applying || self.prompting || self.closing {
            return false;
        }
        if !self.document.dirty() {
            if self.preview_touched {
                self.finish_close(window.window_handle(), cx);
                return false;
            }
            return true;
        }
        self.prompting = true;
        let handle = window.window_handle();
        let response = window.prompt(
            PromptLevel::Warning,
            "Apply changes before closing?",
            Some("Unapplied curve and inspector settings will be lost if you discard them."),
            &["Apply", "Discard", "Cancel"],
            cx,
        );
        cx.spawn(async move |view, cx| {
            let response = response.await.ok();
            let _ = view.update(cx, |shell, cx| {
                shell.prompting = false;
                if response == Some(0) {
                    shell.apply(Some(handle), cx);
                } else if response == Some(1) {
                    shell.finish_close(handle, cx);
                }
            });
        })
        .detach();
        false
    }

    fn toggle_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        self.preview_error = None;
        if on
            && self
                .status
                .as_ref()
                .and_then(|status| status.device.as_ref())
                .is_none()
        {
            self.preview_error = Some("Connect a controller to preview on LEDs".into());
            cx.notify();
            return;
        }
        self.preview_enabled = on;
        self.preview_switch.update(cx, |switch, cx| {
            switch.set_checked(on);
            cx.notify();
        });
        if on {
            if let Some(t) = self.preview_at {
                self.send_preview(Change::Show(t), cx);
            }
        } else if self.preview_touched {
            self.send_preview(Change::End, cx);
        }
        cx.notify();
    }

    fn send_preview(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.preview_driver.is_none() {
            let Ok(path) = daemon::socket_path() else {
                return;
            };
            let (input, feed) = led_preview::channel();
            let (tx, rx) = async_channel::bounded(2);
            let worker = cx
                .background_executor()
                .spawn(led_preview::run(path, feed, tx));
            let handle = cx.spawn(async move |view, cx| {
                let _worker = worker;
                while let Ok(error) = rx.recv().await {
                    if view
                        .update(cx, |shell, cx| {
                            shell.preview_error = Some(error);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            self.preview_driver = Some((input, handle));
        }
        if let Some((input, _)) = &self.preview_driver {
            self.preview_touched |= matches!(change, Change::Show(_));
            self.preview_error = None;
            input.push(change);
        }
    }

    fn finish_close(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        self.closing = true;
        self.preview_driver = None;
        let socket = self
            .preview_touched
            .then(|| daemon::socket_path().ok())
            .flatten();
        let job = cx.background_executor().spawn(async move {
            if let Some(socket) = socket {
                led_preview::clear(&socket).await;
            }
        });
        cx.spawn(async move |_, cx| {
            job.await;
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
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
        let note = self
            .save_error
            .as_deref()
            .or(self.start_error.as_deref())
            .or(self.preview_error.as_deref())
            .unwrap_or_else(|| {
                if self.applying {
                    return "Applying…";
                }
                if self.file_changed {
                    return "Config changed on disk · Revert to reload";
                }
                if self.document.dirty() {
                    "Unsaved changes"
                } else if self.document.daemon_confirmed {
                    "Saved · matches daemon"
                } else {
                    "No changes"
                }
            });
        let apply_view = cx.weak_entity();
        let revert_view = cx.weak_entity();
        let key_view = cx.weak_entity();
        let apply = Button::new(if self.applying {
            "Applying…"
        } else {
            "Apply to daemon"
        })
        .id(2)
        .disabled(self.applying || !self.document.dirty() || self.status.is_none())
        .on_activate(move |_, cx| {
            let _ = apply_view.update(cx, |shell, cx| shell.apply(None, cx));
        });
        let revert = Button::new("Revert")
            .id(1)
            .variant(Variant::Outline)
            .disabled(self.applying || (!self.document.dirty() && !self.file_changed))
            .on_activate(move |_, cx| {
                let _ = revert_view.update(cx, |shell, cx| shell.revert(cx));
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
        let preview_temp = self.preview_temperature();
        let mut data = plot_data(plot_width, &self.document.edited, preview_temp, palette);
        if self.preview_at.is_none()
            && let Some((_, rgb)) = &mut data.marker
            && let Some(actual) = self
                .status
                .as_ref()
                .and_then(|status| status.rgb.as_deref())
                .and_then(live::parse_hex)
        {
            *rgb = actual;
        }
        self.plot.update(cx, |plot, cx| plot.sync(data, cx));
        let problems = self.document.edited.validate().err().unwrap_or_default();
        self.table.update(cx, |table, cx| {
            table.sync(&self.document.edited.curve, &problems, cx)
        });
        let plot_style = div()
            .w_full()
            .h(px(plot_height))
            .flex_none()
            .style()
            .clone();
        let preview_view = cx.weak_entity();
        let preview_row = div()
            .flex_none()
            .h(px(32.0))
            .flex()
            .items_center()
            .gap(px(9.0))
            .text_size(px(12.0))
            .text_color(palette.text_secondary)
            .child(div().flex_none().child("Preview at"))
            .child(div().flex_1().min_w_0().child(self.slider.clone()))
            .child(
                div()
                    .flex_none()
                    .font_family(crate::assets::MONO)
                    .child(format!("{:.1} °C", preview_temp.unwrap_or(79.0))),
            )
            .child(
                Button::new("Follow live")
                    .id(8)
                    .variant(Variant::Link)
                    .size(Size::Small)
                    .disabled(self.preview_at.is_none())
                    .on_activate(move |_, cx| {
                        let _ = preview_view.update(cx, |shell, cx| {
                            shell.preview_at = None;
                            if shell.preview_enabled && shell.preview_touched {
                                shell.send_preview(Change::End, cx);
                            }
                            shell.sync_slider(cx);
                            cx.notify();
                        });
                    }),
            );
        let preview_row = preview_row.child(div().flex_none().child(self.preview_switch.clone()));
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
            .child(preview_row)
            .child(self.plot.clone().cached(plot_style))
            .child(self.table.clone());
        self.settings.update(cx, |settings, cx| {
            settings.sync(&self.document.edited, &problems, cx)
        });
        self.headers.update(cx, |headers, cx| {
            headers.sync(&self.document.edited.headers, cx)
        });
        let inspector = div()
            .id("trgb-inspector")
            .overflow_y_scroll()
            .flex_none()
            .w(px(inspector_width))
            .bg(palette.bg_row_alt)
            .border_l_1()
            .border_color(palette.border_default)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(live::render(
                palette,
                self.status.as_ref(),
                &self.history,
                self.preview_at.map(|t| {
                    let config = &self.document.edited;
                    (
                        t,
                        Engine::colour_at(&config.curve, t, config.response.indigo_at_limit),
                    )
                }),
            ))
            .child(self.settings.clone())
            .child(self.headers.clone())
            .children(
                problems
                    .iter()
                    .filter(|problem| problem.field == "headers")
                    .map(|problem| {
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.status_error)
                            .child(problem.message)
                    }),
            );

        div()
            .size_full()
            .on_key_down(move |event, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.control
                    && !key.modifiers.alt
                    && !key.modifiers.platform
                    && matches!(key.key.as_str(), "s" | "z")
                {
                    let _ = key_view.update(cx, |shell, cx| {
                        if key.key == "s" {
                            shell.apply(None, cx);
                        } else {
                            let changed = if key.modifiers.shift {
                                shell.document.redo()
                            } else {
                                shell.document.undo()
                            };
                            if changed {
                                shell.sync_preset(cx);
                                cx.notify();
                            }
                        }
                    });
                    cx.stop_propagation();
                    return;
                }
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
            .child(toolbar::render(
                palette,
                link,
                self.presets.clone(),
                revert,
                apply,
            ))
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
    preview: Option<f64>,
    palette: theme::Palette,
) -> PlotData {
    let indigo_at_limit = config.response.indigo_at_limit;
    let marker = preview.map(|t| (t, Engine::colour_at(&config.curve, t, indigo_at_limit)));
    PlotData {
        width,
        curve: config.curve.clone(),
        indigo_at_limit,
        marker,
        palette,
        thresholds: config
            .alarm
            .enabled
            .then_some((config.alarm.flash_at_c, config.alarm.clear_below_c)),
    }
}

fn slider_temperature(value: f64) -> f64 {
    (value.clamp(MIN_TEMP_C, MAX_TEMP_C) * 2.0).round() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manual_preview_snaps_to_half_degree_and_stays_in_plot() {
        assert_eq!(slider_temperature(72.23), 72.0);
        assert_eq!(slider_temperature(72.27), 72.5);
        assert_eq!(slider_temperature(10.0), 30.0);
        assert_eq!(slider_temperature(102.1), 100.0);
    }
}
