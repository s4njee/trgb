use std::collections::VecDeque;
use std::time::Duration;

use trgb_core::engine::Output;
use trgb_core::protocol::{Event, Status};

const HISTORY_AGE: Duration = Duration::from_secs(60);
const WRITE_WINDOW: Duration = Duration::from_secs(1);

pub struct Telemetry {
    output: Option<Output>,
    history: VecDeque<(Duration, f64)>,
    writes: VecDeque<Duration>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            output: None,
            history: VecDeque::with_capacity(60),
            writes: VecDeque::with_capacity(64),
        }
    }
}

impl Telemetry {
    pub fn sample(&mut self, now: Duration, output: Option<Output>, wrote: bool) {
        self.output = output;
        if let Some(output) = output
            && self
                .history
                .back()
                .is_none_or(|(then, _)| then.as_secs() != now.as_secs())
        {
            while self.history.front().is_some_and(|(then, _)| {
                now.saturating_sub(*then) >= HISTORY_AGE || self.history.len() == 60
            }) {
                self.history.pop_front();
            }
            self.history.push_back((now, output.tctl_c));
        }
        while self
            .writes
            .front()
            .is_some_and(|then| now.saturating_sub(*then) >= WRITE_WINDOW)
        {
            self.writes.pop_front();
        }
        if wrote {
            self.writes.push_back(now);
        }
    }

    pub fn history(&self, now: Duration) -> Event {
        Event::History {
            tctl: self
                .history
                .iter()
                .filter(|(then, _)| now.saturating_sub(*then) < HISTORY_AGE)
                .map(|(_, tctl)| *tctl)
                .collect(),
        }
    }

    pub fn status(
        &self,
        now: Duration,
        device: Option<&str>,
        config_ok: bool,
        revision: u64,
    ) -> Event {
        let writes_per_s = self
            .writes
            .iter()
            .rev()
            .take_while(|then| now.saturating_sub(**then) < WRITE_WINDOW)
            .count() as f64;
        Event::Status(Status {
            tctl: self.output.map(|out| out.tctl_c),
            smooth: self.output.map(|out| out.smoothed_c),
            cpu_usage_pct: self.output.and_then(|out| out.cpu_usage_pct),
            rgb: self.output.map(|out| {
                let [r, g, b] = out.rgb;
                format!("#{r:02X}{g:02X}{b:02X}")
            }),
            effect: self.output.map(|out| out.effect),
            writes_per_s,
            device: device.map(str::to_owned),
            config_ok,
            config_revision: revision,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trgb_core::engine::Effect;

    #[test]
    fn history_samples_only_once_per_second_and_expires_old_entries() {
        let mut telemetry = Telemetry::default();
        let mut output = Output {
            tctl_c: 70.0,
            smoothed_c: 70.0,
            cpu_usage_pct: Some(42.0),
            rgb: [0, 255, 0],
            effect: Effect::Static,
            changed: true,
        };
        for i in 0..=60_u32 {
            output.tctl_c = f64::from(i);
            let time = Duration::from_secs(u64::from(i));
            telemetry.sample(time, Some(output), true);
            telemetry.sample(time + Duration::from_millis(100), Some(output), false);
        }
        let now = Duration::from_secs(60);
        assert!(
            matches!(telemetry.history(now), Event::History { tctl } if tctl.len() == 60 && tctl[0] == 1.0 && tctl[59] == 60.0)
        );
        assert!(
            matches!(telemetry.status(now, Some("hidraw3"), true, 1), Event::Status(s) if s.writes_per_s == 1.0 && s.device.as_deref() == Some("hidraw3") && s.config_revision == 1 && s.cpu_usage_pct == Some(42.0))
        );
        assert!(
            matches!(telemetry.status(now + WRITE_WINDOW, None, true, 1), Event::Status(s) if s.writes_per_s == 0.0)
        );
    }
}
