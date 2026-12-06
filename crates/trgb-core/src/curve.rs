//! Interpolation, presets, and edits shared by the GUI and daemon.

use crate::colour::{heat_to_hue, hue_to_heat};
use crate::config::{
    Curve, MAX_POINTS, MAX_TEMP_C, MIN_POINT_GAP_C, MIN_POINTS, MIN_TEMP_C, Point, Preset,
};

impl Default for Curve {
    fn default() -> Self {
        Self::from_stops(Preset::Balanced, [70.0, 79.0, 88.0])
    }
}

impl Curve {
    fn from_stops(preset: Preset, [green, yellow, red]: [f64; 3]) -> Self {
        Self {
            preset,
            points: vec![
                Point::new(green, 0.0),
                Point::new(yellow, 0.5),
                Point::new(red, 1.0),
            ],
        }
    }

    /// Custom is not a selectable preset and has no predefined points.
    pub fn from_preset(preset: Preset) -> Option<Self> {
        match preset {
            Preset::Quiet => Some(Self::from_stops(preset, [75.0, 85.0, 92.0])),
            Preset::Balanced => Some(Self::default()),
            Preset::Aggressive => Some(Self::from_stops(preset, [60.0, 72.0, 82.0])),
            Preset::Custom => None,
        }
    }

    /// Linearly interpolate within the curve, clamping at its first and last points.
    pub fn heat_at(&self, tctl_c: f64) -> f64 {
        let right = self.points.partition_point(|p| p.tctl_c < tctl_c);
        match (
            right.checked_sub(1).and_then(|i| self.points.get(i)),
            self.points.get(right),
        ) {
            (_, Some(b)) if tctl_c == b.tctl_c => b.heat,
            (Some(a), Some(b)) => {
                let factor = (tctl_c - a.tctl_c) / (b.tctl_c - a.tctl_c);
                a.heat + (b.heat - a.heat) * factor
            }
            (Some(p), None) | (None, Some(p)) => p.heat,
            (None, None) => 0.0,
        }
    }

    pub fn can_insert_midpoint(&self) -> bool {
        self.midpoint().is_some()
    }

    /// Split the widest gap that has room for a point, preserving the curve's
    /// shape. Returns the index of the new point. Equal gaps favor the colder one.
    pub fn insert_midpoint(&mut self) -> Option<usize> {
        let (index, midpoint) = self.midpoint()?;
        self.points
            .insert(index, Point::new(midpoint, self.heat_at(midpoint)));
        self.preset = Preset::Custom;
        Some(index)
    }

    fn midpoint(&self) -> Option<(usize, f64)> {
        if self.points.len() >= MAX_POINTS {
            return None;
        }
        let mut widest = None;
        let mut widest_gap = 0.0;
        for (i, pair) in self.points.windows(2).enumerate() {
            let [a, b] = [pair[0].tctl_c, pair[1].tctl_c];
            let gap = b - a;
            let midpoint = a.midpoint(b);
            if gap > widest_gap
                && midpoint - a >= MIN_POINT_GAP_C
                && b - midpoint >= MIN_POINT_GAP_C
            {
                widest_gap = gap;
                widest = Some((i + 1, midpoint));
            }
        }
        widest
    }

    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.points.len() || self.points.len() <= MIN_POINTS {
            return false;
        }
        self.points.remove(i);
        self.preset = Preset::Custom;
        true
    }

    /// Round movement to 0.5 °C and one-degree hue steps, then clamp
    /// temperature between neighbors. Untouched coordinates keep their exact
    /// value, including finer-grained hand-edited values or new midpoints.
    pub fn move_point(&mut self, i: usize, tctl_c: f64, heat: f64) -> bool {
        let Some(&old) = self.points.get(i) else {
            return false;
        };
        if !tctl_c.is_finite() || !heat.is_finite() {
            return false;
        }
        let prev = i.checked_sub(1).and_then(|j| self.points.get(j));
        let next = self.points.get(i + 1);
        let min = prev.map_or(MIN_TEMP_C, |point| {
            let boundary = point.tctl_c + MIN_POINT_GAP_C;
            if boundary - point.tctl_c < MIN_POINT_GAP_C {
                boundary.next_up()
            } else {
                boundary
            }
        });
        let max = next.map_or(MAX_TEMP_C, |point| {
            let boundary = point.tctl_c - MIN_POINT_GAP_C;
            if point.tctl_c - boundary < MIN_POINT_GAP_C {
                boundary.next_down()
            } else {
                boundary
            }
        });
        if min > max {
            return false;
        }
        let tctl_c = if tctl_c == old.tctl_c {
            old.tctl_c
        } else {
            ((tctl_c * 2.0).round() / 2.0).clamp(min, max)
        };
        let heat = if heat == old.heat {
            old.heat
        } else {
            hue_to_heat(heat_to_hue(heat).round())
        };
        let edited = Point::new(tctl_c, heat);
        if edited == old {
            return false;
        }
        self.points[i] = edited;
        self.preset = Preset::Custom;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::heat_to_rgb;
    use crate::config::Config;

    fn validate(curve: &Curve) {
        let config = Config {
            curve: curve.clone(),
            ..Config::default()
        };
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn presets_and_endpoint_clamping() {
        for (preset, stops) in [
            (Preset::Quiet, [75.0, 85.0, 92.0]),
            (Preset::Balanced, [70.0, 79.0, 88.0]),
            (Preset::Aggressive, [60.0, 72.0, 82.0]),
        ] {
            let curve = Curve::from_preset(preset).unwrap();
            assert_eq!(curve.preset, preset);
            assert_eq!(
                curve.points.iter().map(|p| p.tctl_c).collect::<Vec<_>>(),
                stops
            );
            assert_eq!(curve.heat_at(stops[0] - 1.0), 0.0);
            assert_eq!(curve.heat_at(stops[1]), 0.5);
            assert_eq!(curve.heat_at(stops[2] + 1.0), 1.0);
            validate(&curve);
        }
        assert!(Curve::from_preset(Preset::Custom).is_none());

        let curve = Curve {
            preset: Preset::Custom,
            points: vec![Point::new(35.0, 0.75), Point::new(65.0, 0.25)],
        };
        assert_eq!(curve.heat_at(30.0), 0.75);
        assert_eq!(curve.heat_at(50.0), 0.5);
        assert_eq!(curve.heat_at(70.0), 0.25);
    }

    #[test]
    fn balanced_golden_colours_and_prototype_formula_agree() {
        let balanced = Curve::default();
        for (temp, rgb) in [
            (58.0, [0, 255, 0]),
            (70.0, [0, 255, 0]),
            (79.0, [255, 255, 0]),
            (85.0, [255, 85, 0]),
            (88.0, [255, 0, 0]),
            (95.0, [255, 0, 0]),
        ] {
            assert_eq!(heat_to_rgb(balanced.heat_at(temp)), rgb);
        }

        for tenths in 300..=1000 {
            let t = f64::from(tenths) / 10.0;
            let hue = (120.0 * (88.0 - t) / 18.0).clamp(0.0, 120.0);
            let c_reference = if hue <= 60.0 {
                [255, (255.0 * hue / 60.0).round() as u8, 0]
            } else {
                [(255.0 * (120.0 - hue) / 60.0).round() as u8, 255, 0]
            };
            let actual = heat_to_rgb(balanced.heat_at(t));
            for (channel, reference) in actual.into_iter().zip(c_reference) {
                assert!(
                    channel.abs_diff(reference) <= 1,
                    "Tctl {t}: {actual:?} vs. {c_reference:?}"
                );
            }
        }
    }

    #[test]
    fn add_point_splits_the_widest_gap_and_preserves_the_curve() {
        let original = Curve::from_preset(Preset::Aggressive).unwrap();
        let mut curve = original.clone();
        assert!(curve.can_insert_midpoint());
        assert_eq!(curve.insert_midpoint(), Some(1));
        assert_eq!(curve.preset, Preset::Custom);
        assert_eq!(curve.points[1], Point::new(66.0, 0.25));
        for t in 30..=100 {
            assert!((curve.heat_at(f64::from(t)) - original.heat_at(f64::from(t))).abs() < 1e-12);
        }
        while curve.can_insert_midpoint() {
            assert!(curve.insert_midpoint().is_some());
        }
        assert_eq!(curve.points.len(), MAX_POINTS);
        assert_eq!(curve.insert_midpoint(), None);
        validate(&curve);
    }

    #[test]
    fn tight_curves_cannot_add_or_remove_points() {
        let mut curve = Curve {
            preset: Preset::Custom,
            points: vec![Point::new(55.0, 0.0), Point::new(56.0, 1.0)],
        };
        assert!(!curve.can_insert_midpoint());
        assert_eq!(curve.insert_midpoint(), None);
        assert!(!curve.remove(0));
        validate(&curve);
    }

    #[test]
    fn moving_clamps_and_quantizes_but_noop_edits_keep_the_preset() {
        let mut curve = Curve::default();
        assert!(!curve.move_point(1, 79.01, 0.5));
        assert!(!curve.move_point(3, 40.0, 0.5));
        assert!(!curve.move_point(1, f64::NAN, 0.5));
        assert_eq!(curve.preset, Preset::Balanced);

        assert!(curve.move_point(1, 83.2, hue_to_heat(29.7)));
        assert_eq!(curve.points[1], Point::new(83.0, hue_to_heat(30.0)));
        assert!(curve.move_point(1, 100.0, 1.2));
        assert_eq!(curve.points[1], Point::new(87.0, 1.0));
        assert!(curve.move_point(0, 22.0, -1.0));
        assert_eq!(curve.points[0], Point::new(30.0, 0.0));
        assert!(curve.move_point(2, 200.0, 1.0));
        assert_eq!(curve.points[2], Point::new(100.0, 1.0));
        assert!(curve.remove(1));
        assert_eq!(curve.preset, Preset::Custom);
        validate(&curve);
    }

    #[test]
    fn moves_next_to_hand_edited_points_keep_the_actual_float_gap_valid() {
        let mut curve = Curve {
            preset: Preset::Custom,
            points: vec![Point::new(31.3, 0.0), Point::new(40.123, 1.0)],
        };
        assert!(curve.move_point(1, 30.0, 1.0));
        validate(&curve);
        let tctl = curve.points[1].tctl_c;
        assert!(curve.move_point(1, tctl, 0.54));
        assert_eq!(curve.points[1].tctl_c, tctl);
        validate(&curve);
    }
}
