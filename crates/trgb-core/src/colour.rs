//! The green → yellow → red mapping shared by the LEDs and the editor.

pub const MAX_HUE_DEG: f64 = 120.0;
pub const PEAK_PURPLE: [u8; 3] = [0x10, 0x00, 0xFC];
pub const PEAK_START_C: f64 = 94.0;
pub const PEAK_FULL_C: f64 = 95.0;

pub fn heat_to_hue(heat: f64) -> f64 {
    let heat = if heat.is_nan() {
        0.0
    } else {
        heat.clamp(0.0, 1.0)
    };
    MAX_HUE_DEG * (1.0 - heat)
}

pub fn hue_to_heat(hue: f64) -> f64 {
    if hue.is_nan() {
        0.0
    } else {
        1.0 - hue.clamp(0.0, MAX_HUE_DEG) / MAX_HUE_DEG
    }
}

pub fn heat_to_rgb(heat: f64) -> [u8; 3] {
    let hue = heat_to_hue(heat);
    if hue <= 60.0 {
        [255, (255.0 * hue / 60.0).round() as u8, 0]
    } else {
        [(255.0 * (MAX_HUE_DEG - hue) / 60.0).round() as u8, 255, 0]
    }
}

/// The settled colour for a preview or swatch at a given temperature.
pub fn settled_rgb(heat: f64, temp_c: f64, indigo_at_limit: bool) -> [u8; 3] {
    blend_peak_purple(heat_to_rgb(heat), peak_target(temp_c, indigo_at_limit))
}

pub(crate) fn peak_target(temp_c: f64, enabled: bool) -> f64 {
    if !enabled || temp_c.is_nan() {
        return 0.0;
    }
    let t = ((temp_c - PEAK_START_C) / (PEAK_FULL_C - PEAK_START_C)).clamp(0.0, 1.0);
    // Ease into and out of the purple band without a corner at either edge.
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn blend_peak_purple(base: [u8; 3], mix: f64) -> [u8; 3] {
    if mix == 0.0 {
        return base;
    }
    if mix == 1.0 {
        return PEAK_PURPLE;
    }
    std::array::from_fn(|i| {
        let start = f64::from(base[i]);
        (start + (f64::from(PEAK_PURPLE[i]) - start) * mix).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_colours_and_rounding() {
        assert_eq!(heat_to_rgb(0.0), [0, 255, 0]);
        assert_eq!(heat_to_rgb(0.25), [128, 255, 0]);
        assert_eq!(heat_to_rgb(0.5), [255, 255, 0]);
        assert_eq!(heat_to_rgb(0.75), [255, 128, 0]);
        assert_eq!(heat_to_rgb(1.0), [255, 0, 0]);
        assert_eq!(heat_to_rgb(-0.1), [0, 255, 0]);
        assert_eq!(heat_to_rgb(1.1), [255, 0, 0]);
    }

    #[test]
    fn purple_eases_across_the_full_degree() {
        for (temp, expected) in [
            (93.9, [255, 0, 0]),
            (94.0, [255, 0, 0]),
            (94.25, [218, 0, 39]),
            (94.5, [136, 0, 126]),
            (94.75, [53, 0, 213]),
            (95.0, [16, 0, 252]),
            (95.1, [16, 0, 252]),
        ] {
            assert_eq!(settled_rgb(1.0, temp, true), expected, "at {temp} °C");
            assert_eq!(settled_rgb(1.0, temp, false), [255, 0, 0]);
        }
    }

    #[test]
    fn integer_hue_round_trips() {
        for degree in 0..=120 {
            assert!(
                (heat_to_hue(hue_to_heat(f64::from(degree))) - f64::from(degree)).abs() < 1e-12
            );
        }
    }
}
