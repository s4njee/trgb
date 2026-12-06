use std::time::Duration;

use crate::config::Response;

/// An exponential moving average with independent rise and fall time constants.
#[derive(Debug, Clone)]
pub struct Ema {
    rise_tau_s: f64,
    fall_tau_s: f64,
    value: Option<f64>,
}

impl Ema {
    pub fn new(response: &Response) -> Self {
        Self {
            rise_tau_s: response.rise_tau_s,
            fall_tau_s: response.fall_tau_s,
            value: None,
        }
    }

    /// Change the response without discarding the running temperature.
    pub fn reconfigure(&mut self, response: &Response) {
        self.rise_tau_s = response.rise_tau_s;
        self.fall_tau_s = response.fall_tau_s;
    }

    /// Filter a finite temperature sample. The first sample seeds the filter.
    pub fn step(&mut self, sample: f64, dt: Duration) -> f64 {
        let next = match self.value {
            None => sample,
            Some(value) => {
                let tau = if sample > value {
                    self.rise_tau_s
                } else {
                    self.fall_tau_s
                };
                if tau == 0.0 {
                    sample
                } else {
                    let alpha = -(-dt.as_secs_f64() / tau).exp_m1();
                    value + (sample - value) * alpha
                }
            }
        };
        self.value = Some(next);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rises_and_falls_by_sixty_three_percent_at_each_time_constant() {
        let mut ema = Ema::new(&Response::default());
        let rise = Duration::from_millis(250);
        assert_eq!(ema.step(66.0, Duration::ZERO), 66.0);
        let smoothed = ema.step(90.0, rise);
        let moved_fraction = 1.0 - (-1.0_f64).exp();
        assert!(((smoothed - 66.0) / 24.0 - moved_fraction).abs() < 1e-12);
        let cooled = ema.step(66.0, Duration::from_secs(1));
        assert!(((smoothed - cooled) / (smoothed - 66.0) - moved_fraction).abs() < 1e-12);
    }

    #[test]
    fn positive_tau_uses_actual_elapsed_time() {
        let mut ema = Ema::new(&Response::default());
        assert_eq!(ema.step(68.0, Duration::from_secs(10)), 68.0);
        assert_eq!(ema.step(85.0, Duration::ZERO), 68.0);
        assert_eq!(ema.step(85.0, Duration::from_secs(60)), 85.0);
    }

    #[test]
    fn zero_tau_passes_through_and_reconfiguration_preserves_state() {
        let mut ema = Ema::new(&Response::default());
        ema.step(80.0, Duration::ZERO);
        ema.reconfigure(&Response {
            rise_tau_s: 0.0,
            fall_tau_s: 0.5,
            ..Response::default()
        });
        assert_eq!(ema.step(70.0, Duration::ZERO), 80.0);
        assert_eq!(ema.step(90.0, Duration::ZERO), 90.0);
        ema.reconfigure(&Response {
            rise_tau_s: 0.0,
            fall_tau_s: 0.0,
            ..Response::default()
        });
        assert_eq!(ema.step(70.0, Duration::ZERO), 70.0);
    }
}
