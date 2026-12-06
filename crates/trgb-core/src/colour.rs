//! The green → yellow → red mapping shared by the LEDs and the editor.

pub const MAX_HUE_DEG: f64 = 120.0;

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
    fn integer_hue_round_trips() {
        for degree in 0..=120 {
            assert!(
                (heat_to_hue(hue_to_heat(f64::from(degree))) - f64::from(degree)).abs() < 1e-12
            );
        }
    }
}
