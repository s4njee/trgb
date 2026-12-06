use gpui::{App, Global, Rgba, WindowAppearance};
use mkit::core::theme::{self as mk, Theme};

pub mod tokens;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeChoice {
    pub fn from_env() -> Self {
        match std::env::var("TRGB_THEME").as_deref() {
            Ok("light") => Self::Light,
            Ok("system") => Self::System,
            _ => Self::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub bg_app: Rgba,
    pub bg_toolbar: Rgba,
    pub bg_panel: Rgba,
    pub bg_chrome: Rgba,
    pub bg_row_alt: Rgba,
    pub bg_elevated: Rgba,
    pub bg_control: Rgba,
    pub bg_control_active: Rgba,
    pub bg_track: Rgba,
    pub border_default: Rgba,
    pub border_strong: Rgba,
    pub chart_grid: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_dim: Rgba,
    pub accent: Rgba,
    pub accent_ink: Rgba,
    pub text_on_accent: Rgba,
    pub focus_ring: Rgba,
    pub status_ok: Rgba,
    pub status_error: Rgba,
    pub status_warn: Rgba,
    pub status_offline: Rgba,
    pub disabled: Rgba,
    pub status_error_tint: Rgba,
}

const fn color(hex: u32) -> Rgba {
    transparent_color(hex, 1.0)
}

const fn transparent_color(hex: u32, alpha: f32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: alpha,
    }
}

#[derive(Clone, Copy)]
pub struct AppTheme {
    pub choice: ThemeChoice,
    pub is_dark: bool,
    pub palette: Palette,
}

impl Global for AppTheme {}

impl AppTheme {
    pub fn resolve(choice: ThemeChoice, appearance: WindowAppearance) -> Self {
        let is_dark = match choice {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            ThemeChoice::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        let palette = if is_dark {
            tokens::dark::PALETTE
        } else {
            tokens::light::PALETTE
        };
        Self {
            choice,
            is_dark,
            palette,
        }
    }

    pub fn mkit(self) -> Theme {
        let mut theme = if self.is_dark {
            mk::SHADCN_DARK
        } else {
            mk::LIGHT
        };
        let p = self.palette;
        theme.colors.background = p.bg_app;
        theme.colors.surface = p.bg_control;
        theme.colors.elevated_surface = p.bg_elevated;
        theme.colors.text = p.text_primary;
        theme.colors.text_muted = p.text_muted;
        theme.colors.border = p.border_default;
        theme.colors.accent = p.accent;
        theme.colors.accent_text = p.text_on_accent;
        theme.colors.focus = p.focus_ring;
        theme.colors.success = p.status_ok;
        theme.colors.warning = p.status_warn;
        theme.colors.danger = p.status_error;
        theme.colors.disabled = p.disabled;
        theme.typography.caption = 11.0;
        theme.typography.body = 12.0;
        theme.typography.body_emphasis = 12.0;
        theme.controls.small = 24.0;
        theme.controls.medium = 28.0;
        theme.borders.strong = 2.0;
        theme
    }
}

pub fn apply(choice: ThemeChoice, appearance: WindowAppearance, cx: &mut App) {
    let theme = AppTheme::resolve(choice, appearance);
    mk::set_theme(cx, theme.mkit());
    cx.set_global(theme);
    cx.refresh_windows();
}

pub fn palette(cx: &App) -> Palette {
    cx.global::<AppTheme>().palette
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_is_default_and_only_system_choice_follows_appearance() {
        assert_eq!(ThemeChoice::default(), ThemeChoice::Dark);
        assert!(AppTheme::resolve(ThemeChoice::Dark, WindowAppearance::Light).is_dark);
        assert!(!AppTheme::resolve(ThemeChoice::Light, WindowAppearance::Dark).is_dark);
        assert!(AppTheme::resolve(ThemeChoice::System, WindowAppearance::VibrantDark).is_dark);
        assert!(!AppTheme::resolve(ThemeChoice::System, WindowAppearance::VibrantLight).is_dark);
    }

    #[test]
    fn both_modes_use_amber_with_distinct_high_contrast_ink() {
        for mode in [ThemeChoice::Dark, ThemeChoice::Light] {
            let theme = AppTheme::resolve(mode, WindowAppearance::Light);
            assert_eq!(theme.palette.accent, color(0xF59E0B));
            assert_eq!(theme.mkit().colors.accent, theme.palette.accent);
            assert_ne!(theme.palette.accent_ink, theme.palette.accent);
            assert_eq!(theme.mkit().colors.focus, theme.palette.focus_ring);
        }
    }
}
