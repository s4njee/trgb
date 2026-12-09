use crate::theme::{self, Palette};
use gpui::{
    AppContext, Context, Div, Entity, EventEmitter, FontWeight, IntoElement, ParentElement, Render,
    Styled, Window, div, px,
};
use mkit::scrubbable_number_field::{ScrubbableNumberField, ValueChanged};
use mkit::switch::{ChangeRequested, Switch};
use trgb_core::config::{
    Alarm, Config, MAX_CPU_USAGE_BOOST_PCT, MAX_FALL_TAU_S, MAX_POLL_MS, MAX_RISE_TAU_S,
    MIN_POLL_MS, Response, ValidationProblem,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Number {
    Poll,
    Rise,
    Fall,
    CpuUsageBoost,
    Flash,
    Hold,
    Clear,
}
impl Number {
    fn field(self) -> &'static str {
        match self {
            Self::Poll => "response.poll_ms",
            Self::Rise => "response.rise_tau_s",
            Self::Fall => "response.fall_tau_s",
            Self::CpuUsageBoost => "response.cpu_usage_boost_pct",
            Self::Flash => "alarm.flash_at_c",
            Self::Hold => "alarm.hold_s",
            Self::Clear => "alarm.clear_below_c",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Poll => "Poll interval",
            Self::Rise => "Rise smoothing",
            Self::Fall => "Fall smoothing",
            Self::CpuUsageBoost => "CPU load boost",
            Self::Flash => "Flash at",
            Self::Hold => "Held for",
            Self::Clear => "Stop below",
        }
    }
    fn unit(self) -> &'static str {
        match self {
            Self::Poll => "ms",
            Self::CpuUsageBoost => "%",
            Self::Flash | Self::Clear => "°C",
            _ => "s",
        }
    }
    fn value(self, response: &Response, alarm: &Alarm) -> f64 {
        match self {
            Self::Poll => response.poll_ms as f64,
            Self::Rise => response.rise_tau_s,
            Self::Fall => response.fall_tau_s,
            Self::CpuUsageBoost => f64::from(response.cpu_usage_boost_pct),
            Self::Flash => alarm.flash_at_c,
            Self::Hold => alarm.hold_s,
            Self::Clear => alarm.clear_below_c,
        }
    }
    fn field_editor(self, value: f64, disabled: bool) -> ScrubbableNumberField {
        let (min, max, step) = match self {
            Self::Poll => (Some(MIN_POLL_MS as f64), Some(MAX_POLL_MS as f64), 10.0),
            Self::Rise => (Some(0.0), Some(MAX_RISE_TAU_S), 0.05),
            Self::Fall => (Some(0.0), Some(MAX_FALL_TAU_S), 0.05),
            Self::CpuUsageBoost => (Some(0.0), Some(f64::from(MAX_CPU_USAGE_BOOST_PCT)), 5.0),
            Self::Flash | Self::Clear => (None, None, 0.5),
            Self::Hold => (Some(0.0), None, 0.5),
        };
        ScrubbableNumberField::controlled(value)
            .label(self.label())
            .bounds(min, max)
            .step(step)
            .disabled(disabled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Number(Number, f64),
    AlarmEnabled(bool),
    IndigoAtLimit(bool),
}
impl Edit {
    pub fn apply(self, config: &mut Config) {
        match self {
            Edit::AlarmEnabled(on) => config.alarm.enabled = on,
            Edit::IndigoAtLimit(on) => config.response.indigo_at_limit = on,
            Edit::Number(_, value) if !value.is_finite() => {}
            Edit::Number(Number::Poll, v) => {
                config.response.poll_ms = (v.round() as u64).clamp(MIN_POLL_MS, MAX_POLL_MS)
            }
            Edit::Number(Number::Rise, v) => {
                config.response.rise_tau_s = v.clamp(0.0, MAX_RISE_TAU_S)
            }
            Edit::Number(Number::Fall, v) => {
                config.response.fall_tau_s = v.clamp(0.0, MAX_FALL_TAU_S)
            }
            Edit::Number(Number::CpuUsageBoost, v) => {
                config.response.cpu_usage_boost_pct = (v.round() as u8).min(MAX_CPU_USAGE_BOOST_PCT)
            }
            Edit::Number(Number::Flash, v) => config.alarm.flash_at_c = v,
            Edit::Number(Number::Hold, v) => config.alarm.hold_s = v.max(0.0),
            Edit::Number(Number::Clear, v) => config.alarm.clear_below_c = v,
        }
    }
}

pub struct Settings {
    response: [Entity<ScrubbableNumberField>; RESPONSE.len()],
    alarm: [Entity<ScrubbableNumberField>; 3],
    enable: Entity<Switch>,
    enabled: bool,
    indigo: Entity<Switch>,
    indigo_enabled: bool,
    errors: Vec<ValidationProblem>,
}

impl EventEmitter<Edit> for Settings {}
const RESPONSE: [Number; 4] = [
    Number::Poll,
    Number::Rise,
    Number::Fall,
    Number::CpuUsageBoost,
];
const ALARM: [Number; 3] = [Number::Flash, Number::Hold, Number::Clear];

fn fields<const N: usize>(
    numbers: [Number; N],
    config: &Config,
    disabled: bool,
    cx: &mut Context<Settings>,
) -> [Entity<ScrubbableNumberField>; N] {
    numbers.map(|number| {
        let field = cx
            .new(|_| number.field_editor(number.value(&config.response, &config.alarm), disabled));
        cx.subscribe(&field, move |_, _, event: &ValueChanged, cx| {
            cx.emit(Edit::Number(number, event.value))
        })
        .detach();
        field
    })
}

impl Settings {
    pub fn new(config: &Config, cx: &mut Context<Self>) -> Self {
        let enable = cx.new(|_| Switch::controlled("Flash red at the limit", config.alarm.enabled));
        cx.subscribe(&enable, |_, _, event: &ChangeRequested, cx| {
            cx.emit(Edit::AlarmEnabled(event.0))
        })
        .detach();
        let indigo =
            cx.new(|_| Switch::controlled("Purple near 95 °C", config.response.indigo_at_limit));
        cx.subscribe(&indigo, |_, _, event: &ChangeRequested, cx| {
            cx.emit(Edit::IndigoAtLimit(event.0))
        })
        .detach();
        Self {
            response: fields(RESPONSE, config, false, cx),
            alarm: fields(ALARM, config, !config.alarm.enabled, cx),
            enable,
            enabled: config.alarm.enabled,
            indigo,
            indigo_enabled: config.response.indigo_at_limit,
            errors: Vec::new(),
        }
    }

    pub fn sync(
        &mut self,
        config: &Config,
        problems: &[ValidationProblem],
        cx: &mut Context<Self>,
    ) {
        if self.enabled != config.alarm.enabled {
            self.enabled = config.alarm.enabled;
            self.enable.update(cx, |switch, cx| {
                switch.set_checked(self.enabled);
                cx.notify();
            });
            self.alarm = fields(ALARM, config, !self.enabled, cx);
            cx.notify();
        }
        if self.errors != problems {
            self.errors = problems.to_vec();
            cx.notify();
        }
        if self.indigo_enabled != config.response.indigo_at_limit {
            self.indigo_enabled = config.response.indigo_at_limit;
            self.indigo.update(cx, |switch, cx| {
                switch.set_checked(self.indigo_enabled);
                cx.notify();
            });
        }
        for (number, field) in RESPONSE
            .into_iter()
            .zip(&self.response)
            .chain(ALARM.into_iter().zip(&self.alarm))
        {
            let value = number.value(&config.response, &config.alarm);
            field.update(cx, |field, cx| {
                if field.value() != value {
                    field.set_value(value, cx);
                }
            });
        }
    }

    fn row(&self, number: Number, field: Entity<ScrubbableNumberField>, p: Palette) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w_0().child(number.label()))
                    .child(div().w(px(64.0)).flex_none().child(field))
                    .child(
                        div()
                            .w(px(19.0))
                            .flex_none()
                            .text_color(p.text_muted)
                            .child(number.unit()),
                    ),
            )
            .children(
                self.errors
                    .iter()
                    .filter(|problem| problem.field == number.field())
                    .map(|problem| {
                        div()
                            .text_size(px(11.0))
                            .text_color(p.status_error)
                            .child(problem.message)
                    }),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let response = panel(p, "RESPONSE")
            .children(
                RESPONSE
                    .into_iter()
                    .zip(&self.response)
                    .map(|(number, field)| self.row(number, field.clone(), p)),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child("Load adds warmth to the temperature colour. Set to 0% to turn it off."),
            )
            .child(self.indigo.clone());
        let alarm = panel(p, "OVERHEAT ALARM")
            .child(self.enable.clone())
            .children(
                ALARM
                    .into_iter()
                    .zip(&self.alarm)
                    .map(|(number, field)| self.row(number, field.clone(), p)),
            );
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(response)
            .child(alarm)
    }
}

pub fn panel(p: Palette, caption: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .text_size(px(12.0))
        .bg(p.bg_panel)
        .border_1()
        .border_color(p.border_default)
        .rounded(px(4.0))
        .p(px(10.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(caption),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_controls_and_cross_field_validation_remain_separate() {
        let mut config = Config::default();
        Edit::Number(Number::Poll, 2000.0).apply(&mut config);
        assert_eq!(config.response.poll_ms, MAX_POLL_MS);
        Edit::Number(Number::Flash, 90.0).apply(&mut config);
        assert!(
            config
                .validate()
                .unwrap_err()
                .iter()
                .any(|p| p.field == "alarm.clear_below_c")
        );
        Edit::Number(Number::Clear, 87.0).apply(&mut config);
        assert!(config.validate().is_ok());
    }
}
