//! Pure per-sample controller logic. Actual writes and timekeeping belong to the daemon.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::alarm::Alarm;
use crate::colour::{blend_peak_purple, heat_to_rgb, peak_target, settled_rgb};
use crate::config::{Config, Curve, MAX_TEMP_C, MIN_TEMP_C, ValidationProblem};
use crate::filter::Ema;

pub const PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);
const PEAK_RAMP: Duration = Duration::from_millis(800);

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
    pub cpu_usage_pct: Option<f64>,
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
    peak_mix: f64,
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
            peak_mix: 0.0,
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
    pub fn colour_at(curve: &Curve, tctl_c: f64, indigo_at_limit: bool) -> [u8; 3] {
        settled_rgb(curve.heat_at(tctl_c), tctl_c, indigo_at_limit)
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
        self.tick_with_usage(tctl_c, None, now)
    }

    /// Use the aggregate CPU utilization over the latest sampling interval.
    /// Missing samples leave the temperature-only colour unchanged.
    pub fn tick_with_usage(
        &mut self,
        tctl_c: f64,
        cpu_usage_pct: Option<f64>,
        now: Duration,
    ) -> Output {
        let cpu_usage_pct = cpu_usage_pct.filter(|pct| (0.0..=100.0).contains(pct));
        let dt = self
            .last_tick
            .replace(now)
            .map_or(Duration::ZERO, |then| now.saturating_sub(then));
        let smoothed_c = self.filter.step(tctl_c, dt);
        let purple_enabled = self.config.response.indigo_at_limit;
        self.peak_mix = if purple_enabled {
            let target = peak_target(smoothed_c, true);
            // Limit the fade rate by elapsed time, independent of the poll interval.
            let step = (dt.as_secs_f64() / PEAK_RAMP.as_secs_f64()).min(1.0);
            target.clamp(self.peak_mix - step, self.peak_mix + step)
        } else {
            0.0
        };
        if self
            .preview
            .is_some_and(|p| now.saturating_sub(p.updated_at) >= PREVIEW_TIMEOUT)
        {
            self.preview = None;
        }
        let (rgb, effect) = if self.alarm.step(smoothed_c, now) {
            ([255, 0, 0], Effect::Flashing)
        } else if let Some(preview) = self.preview {
            (
                Self::colour_at(&self.config.curve, preview.tctl_c, purple_enabled),
                Effect::Static,
            )
        } else {
            let temperature_heat = self.config.curve.heat_at(smoothed_c);
            let usage_heat = cpu_usage_pct.unwrap_or(0.0) / 100.0
                * (f64::from(self.config.response.cpu_usage_boost_pct) / 100.0);
            let base = heat_to_rgb(temperature_heat + usage_heat);
            (blend_peak_purple(base, self.peak_mix), Effect::Static)
        };
        let changed = self.last_output.replace((rgb, effect)) != Some((rgb, effect));
        Output {
            tctl_c,
            smoothed_c,
            cpu_usage_pct,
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
        config.alarm.enabled = true;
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
                enabled: true,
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

    #[test]
    fn cpu_load_warms_the_colour_without_changing_temperature_or_triggering_the_alarm() {
        let mut config = immediate();
        config.response.cpu_usage_boost_pct = 50;
        config.alarm.enabled = true;
        config.alarm.hold_s = 0.0;
        let mut engine = Engine::new(config).unwrap();

        assert_eq!(
            engine.tick_with_usage(70.0, Some(0.0), seconds(0)).rgb,
            [0, 255, 0]
        );
        let partial = engine.tick_with_usage(70.0, Some(50.0), seconds(1));
        assert_eq!(partial.rgb, [128, 255, 0]);
        assert_eq!(partial.cpu_usage_pct, Some(50.0));
        assert_eq!(partial.smoothed_c, 70.0);
        assert!(partial.changed);
        assert!(!engine.tick_with_usage(70.0, Some(50.0), seconds(2)).changed);
        assert_eq!(
            engine.tick_with_usage(70.0, Some(100.0), seconds(3)).rgb,
            [255, 255, 0]
        );

        let saturated = engine.tick_with_usage(85.0, Some(100.0), seconds(4));
        assert_eq!(
            (saturated.rgb, saturated.effect),
            ([255, 0, 0], Effect::Static)
        );
        assert!(engine.set_preview(Some(70.0), seconds(5)));
        assert_eq!(
            engine.tick_with_usage(85.0, Some(100.0), seconds(6)).rgb,
            [0, 255, 0]
        );
        assert_eq!(
            engine.tick_with_usage(96.0, Some(0.0), seconds(7)).effect,
            Effect::Flashing
        );
    }

    #[test]
    fn disabled_or_unavailable_load_preserves_temperature_only_output() {
        let mut config = immediate();
        let mut engine = Engine::new(config.clone()).unwrap();
        assert_eq!(
            engine.tick_with_usage(70.0, Some(100.0), seconds(0)).rgb,
            [0, 255, 0]
        );
        config.response.cpu_usage_boost_pct = 100;
        engine.set_config(config).unwrap();
        for sample in [None, Some(f64::NAN), Some(-1.0), Some(101.0)] {
            let output = engine.tick_with_usage(70.0, sample, seconds(1));
            assert_eq!(output.rgb, [0, 255, 0]);
            assert_eq!(output.cpu_usage_pct, None);
        }
        assert_eq!(
            engine.tick_with_usage(70.0, Some(100.0), seconds(2)).rgb,
            [255, 0, 0]
        );
    }

    #[test]
    fn balanced_is_solid_red_by_default_at_sustained_95c() {
        let mut engine = Engine::new(Config::default()).unwrap();
        for (at, changed) in [(0, true), (10, false), (60, false)] {
            let output = engine.tick(95.0, seconds(at));
            assert_eq!(
                (output.rgb, output.effect, output.changed),
                ([255, 0, 0], Effect::Static, changed)
            );
        }
    }

    #[test]
    fn purple_ramps_both_ways_after_a_temperature_jump() {
        let mut config = immediate();
        config.response.indigo_at_limit = true;
        let mut engine = Engine::new(config).unwrap();
        let red = [255, 0, 0];
        let purple = [16, 0, 252];
        for (ms, temp, rgb, changed) in [
            (0, 94.0, red, true),
            (100, 95.0, [225, 0, 32], true),
            (400, 95.0, [136, 0, 126], true),
            (800, 95.0, purple, true),
            (900, 95.0, purple, false),
            (1_000, 94.0, [46, 0, 221], true),
            (1_300, 94.0, [136, 0, 126], true),
            (1_700, 94.0, red, true),
            (1_800, 93.9, red, false),
        ] {
            let output = engine.tick(temp, Duration::from_millis(ms));
            assert_eq!(
                (output.rgb, output.effect, output.changed),
                (rgb, Effect::Static, changed),
                "tick at {ms} ms",
            );
        }
    }

    #[test]
    fn purple_preview_shows_the_settled_colour_without_ramping() {
        let mut config = immediate();
        config.response.indigo_at_limit = true;
        let mut engine = Engine::new(config).unwrap();
        engine.set_preview(Some(94.0), seconds(0));
        assert_eq!(engine.tick(70.0, seconds(0)).rgb, [255, 0, 0]);
        engine.set_preview(Some(94.5), seconds(1));
        assert_eq!(engine.tick(70.0, seconds(1)).rgb, [136, 0, 126]);
        engine.set_preview(Some(95.0), seconds(2));
        assert_eq!(engine.tick(70.0, seconds(2)).rgb, [16, 0, 252]);
        engine.set_preview(None, seconds(3));
        assert_eq!(engine.tick(70.0, seconds(3)).rgb, [0, 255, 0]);
    }

    #[test]
    fn disabling_an_active_flash_restores_steady_red_immediately() {
        let mut config = Config::default();
        config.alarm.enabled = true;
        let mut engine = Engine::new(config.clone()).unwrap();
        engine.tick(95.0, seconds(0));
        assert_eq!(engine.tick(95.0, seconds(10)).effect, Effect::Flashing);
        config.alarm.enabled = false;
        engine.set_config(config).unwrap();
        let output = engine.tick(95.0, seconds(11));
        assert_eq!(
            (output.rgb, output.effect, output.changed),
            ([255, 0, 0], Effect::Static, true)
        );
    }
}
