use std::time::Duration;

use crate::config::Alarm as Settings;

/// Stateful overheat alarm. Timestamp arguments use the same monotonic origin.
#[derive(Debug, Clone)]
pub struct Alarm {
    settings: Settings,
    hot_since: Option<Duration>,
    flashing: bool,
}

impl Alarm {
    pub fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            hot_since: None,
            flashing: false,
        }
    }

    /// A new flash threshold or hold time starts a fresh pending hold. An
    /// already-triggered alarm stays latched until the clear rule is met, or
    /// the alarm is disabled.
    pub fn reconfigure(&mut self, settings: &Settings) {
        if settings.flash_at_c != self.settings.flash_at_c
            || settings.hold_s != self.settings.hold_s
            || !settings.enabled
        {
            self.hot_since = None;
        }
        if !settings.enabled {
            self.flashing = false;
        }
        self.settings = settings.clone();
    }

    pub fn step(&mut self, smoothed: f64, now: Duration) -> bool {
        if !self.settings.enabled {
            return false;
        }
        if self.flashing {
            if smoothed < self.settings.clear_below_c {
                self.flashing = false;
                self.hot_since = None;
            }
        } else if smoothed >= self.settings.flash_at_c {
            let start = *self.hot_since.get_or_insert(now);
            if now.saturating_sub(start).as_secs_f64() >= self.settings.hold_s {
                self.flashing = true;
            }
        } else {
            self.hot_since = None;
        }
        self.flashing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(t: u64) -> Duration {
        Duration::from_secs(t)
    }

    fn flashing_enabled() -> Settings {
        Settings {
            enabled: true,
            ..Settings::default()
        }
    }

    #[test]
    fn flashes_at_the_hold_boundary_and_clears_only_below_the_clear_threshold() {
        let mut alarm = Alarm::new(&flashing_enabled());
        assert!(!alarm.step(95.0, seconds(6)));
        assert!(!alarm.step(100.0, seconds(16) - Duration::from_nanos(1)));
        assert!(alarm.step(95.0, seconds(16)));
        assert!(alarm.step(94.0, seconds(17)));
        assert!(alarm.step(92.0, seconds(18)));
        assert!(!alarm.step(91.999, seconds(19)));
        assert!(!alarm.step(100.0, seconds(20)));
    }

    #[test]
    fn dip_below_flash_threshold_resets_pending_hold() {
        let mut alarm = Alarm::new(&flashing_enabled());
        assert!(!alarm.step(95.0, seconds(1)));
        assert!(!alarm.step(94.99, seconds(10)));
        assert!(!alarm.step(95.0, seconds(11)));
        assert!(!alarm.step(95.0, seconds(20)));
        assert!(alarm.step(95.0, seconds(21)));
    }

    #[test]
    fn reload_resets_a_changed_hold_and_disabling_clears_a_triggered_alarm() {
        let mut alarm = Alarm::new(&flashing_enabled());
        assert!(!alarm.step(95.0, seconds(1)));
        alarm.reconfigure(&Settings {
            hold_s: 5.0,
            ..flashing_enabled()
        });
        assert!(!alarm.step(95.0, seconds(9)));
        assert!(alarm.step(95.0, seconds(14)));
        alarm.reconfigure(&Settings {
            flash_at_c: 100.0,
            ..flashing_enabled()
        });
        assert!(alarm.step(95.0, seconds(15)));
        alarm.reconfigure(&Settings {
            enabled: false,
            ..Settings::default()
        });
        assert!(!alarm.step(99.0, seconds(16)));
        alarm.reconfigure(&Settings {
            hold_s: 0.0,
            ..flashing_enabled()
        });
        assert!(alarm.step(95.0, seconds(17)));
    }
}
