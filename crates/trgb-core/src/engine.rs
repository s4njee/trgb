//! Pure per-sample controller logic. Actual writes and timekeeping belong to the daemon.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::alarm::Alarm;
use crate::colour::heat_to_rgb;
use crate::config::{Config, Curve, MAX_TEMP_C, MIN_TEMP_C, ValidationProblem};
use crate::filter::Ema;

pub const PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Static,
    Flashing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Output {
    pub tctl_c: f64,
    pub smoothed_c: f64,
    pub rgb: [u8; 3],
    pub effect: Effect,
    /// Desired lighting differs from the previous tick, or the set of enabled
    /// headers changed. The daemon also writes the latest output on reconnect.
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct Engine {
    config: Config,
    filter: Ema,
    alarm: Alarm,
    last_tick: Option<Duration>,
    last_output: Option<([u8; 3], Effect)>,
    preview: Option<Preview>,
}

#[derive(Debug, Clone, Copy)]
struct Preview {
    tctl_c: f64,
    updated_at: Duration,
}

impl Engine {
    pub fn new(config: Config) -> Result<Self, Vec<ValidationProblem>> {
        config.validate()?;
        Ok(Self {
            filter: Ema::new(&config.response),
            alarm: Alarm::new(&config.alarm),
            config,
            last_tick: None,
            last_output: None,
            preview: None,
        })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn set_config(&mut self, config: Config) -> Result<(), Vec<ValidationProblem>> {
        config.validate()?;
        self.filter.reconfigure(&config.response);
        self.alarm.reconfigure(&config.alarm);
        if self.config.headers != config.headers {
            self.last_output = None;
        }
        self.config = config;
        Ok(())
    }

    /// The editor's simulated swatch and the daemon's normal output use the
    /// same curve-to-colour calculation.
    pub fn colour_at(curve: &Curve, tctl_c: f64) -> [u8; 3] {
        heat_to_rgb(curve.heat_at(tctl_c))
    }

    /// Set or clear a temporary display override. A live overheat alarm
    /// always takes priority. Invalid preview temperatures leave it unchanged.
    pub fn set_preview(&mut self, tctl_c: Option<f64>, now: Duration) -> bool {
        self.preview = match tctl_c {
            Some(tctl_c) if (MIN_TEMP_C..=MAX_TEMP_C).contains(&tctl_c) => Some(Preview {
                tctl_c,
                updated_at: now,
            }),
            Some(_) => return false,
            None => None,
        };
        true
    }

    pub fn preview_deadline(&self) -> Option<Duration> {
        self.preview
            .map(|preview| preview.updated_at.saturating_add(PREVIEW_TIMEOUT))
    }

    pub fn tick(&mut self, tctl_c: f64, now: Duration) -> Output {
        let dt = self
            .last_tick
            .replace(now)
            .map_or(Duration::ZERO, |then| now.saturating_sub(then));
        let smoothed_c = self.filter.step(tctl_c, dt);
        if self
            .preview
            .is_some_and(|p| now.saturating_sub(p.updated_at) >= PREVIEW_TIMEOUT)
        {
            self.preview = None;
        }
        let (rgb, effect) = if self.alarm.step(smoothed_c, now) {
            ([255, 0, 0], Effect::Flashing)
        } else {
            let display_temp = self.preview.map_or(smoothed_c, |p| p.tctl_c);
            (
                Self::colour_at(&self.config.curve, display_temp),
                Effect::Static,
            )
        };
        let changed = self.last_output.replace((rgb, effect)) != Some((rgb, effect));
        Output {
            tctl_c,
            smoothed_c,
            rgb,
            effect,
            changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Alarm as AlarmConfig, Response};

    fn seconds(t: u64) -> Duration {
        Duration::from_secs(t)
    }

    fn immediate() -> Config {
        Config {
            response: Response {
                rise_tau_s: 0.0,
                fall_tau_s: 0.0,
                ..Response::default()
            },
            ..Config::default()
        }
    }

    #[test]
    fn only_colour_effect_and_header_changes_require_an_update() {
        let mut config = immediate();
        config.alarm.hold_s = 1.0;
        let mut engine = Engine::new(config).unwrap();

        let first = engine.tick(55.0, seconds(0));
        assert!(first.changed);
        assert_eq!(first.rgb, [0, 255, 0]);
        assert!(!engine.tick(56.0, seconds(1)).changed);
        assert!(engine.tick(95.0, seconds(2)).changed);
        let hot = engine.tick(95.0, seconds(3));
        assert!(hot.changed);
        assert_eq!((hot.rgb, hot.effect), ([255, 0, 0], Effect::Flashing));
        assert!(!engine.tick(92.0, seconds(4)).changed);
        let cleared = engine.tick(91.0, seconds(5));
        assert!(cleared.changed);
        assert_eq!((cleared.rgb, cleared.effect), ([255, 0, 0], Effect::Static));

        let mut config = engine.config().clone();
        config.headers.jrgb1 = false;
        engine.set_config(config).unwrap();
        assert!(engine.tick(91.0, seconds(6)).changed);
        assert!(!engine.tick(91.0, seconds(7)).changed);
    }

    #[test]
    fn reload_is_validated_and_keeps_the_smoothed_temperature() {
        let mut engine = Engine::new(Config::default()).unwrap();
        engine.tick(70.0, Duration::ZERO);
        let before = engine.tick(85.0, Duration::from_millis(100));
        assert!(before.smoothed_c > 70.0 && before.smoothed_c < 85.0);
        let mut config = engine.config().clone();
        config.response.poll_ms = 0;
        assert!(engine.set_config(config.clone()).is_err());
        assert_eq!(engine.config().response.poll_ms, 100);

        config.response.poll_ms = 200;
        engine.set_config(config).unwrap();
        let after = engine.tick(85.0, Duration::from_millis(100));
        assert_eq!(before.smoothed_c, after.smoothed_c);
        assert!(!after.changed);
    }

    #[test]
    fn preview_uses_exact_curve_colour_and_expires_five_seconds_after_refresh() {
        let mut engine = Engine::new(immediate()).unwrap();
        assert!(engine.set_preview(Some(85.0), seconds(1)));
        assert!(!engine.set_preview(Some(f64::NAN), seconds(2)));
        let output = engine.tick(65.0, seconds(2));
        assert_eq!((output.tctl_c, output.smoothed_c), (65.0, 65.0));
        assert_eq!(output.rgb, [255, 85, 0]);

        assert!(engine.set_preview(Some(79.0), seconds(5)));
        assert_eq!(engine.tick(65.0, seconds(6)).rgb, [255, 255, 0]);
        assert_eq!(
            engine.tick(65.0, seconds(10) - Duration::from_nanos(1)).rgb,
            [255, 255, 0]
        );
        let expired = engine.tick(65.0, seconds(10));
        assert!(expired.changed);
        assert_eq!(expired.rgb, [0, 255, 0]);
        assert!(engine.set_preview(Some(88.0), seconds(11)));
        assert!(engine.set_preview(None, seconds(11)));
        assert!(!engine.tick(65.0, seconds(11)).changed);
    }

    #[test]
    fn preview_neither_triggers_nor_hides_a_real_alarm() {
        let config = Config {
            alarm: AlarmConfig {
                hold_s: 0.0,
                ..AlarmConfig::default()
            },
            ..immediate()
        };
        let mut engine = Engine::new(config).unwrap();
        engine.set_preview(Some(100.0), seconds(0));
        assert_eq!(engine.tick(60.0, seconds(0)).effect, Effect::Static);
        engine.set_preview(Some(30.0), seconds(1));
        let hot = engine.tick(95.0, seconds(1));
        assert_eq!((hot.rgb, hot.effect), ([255, 0, 0], Effect::Flashing));
        let cooled = engine.tick(91.0, seconds(2));
        assert_eq!((cooled.rgb, cooled.effect), ([0, 255, 0], Effect::Static));
    }
}
