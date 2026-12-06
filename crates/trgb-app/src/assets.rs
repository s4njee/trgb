use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

pub const SANS: &str = "IBM Plex Sans";
pub const MONO: &str = "IBM Plex Mono";

macro_rules! fonts {
    ($($name:literal),+ $(,)?) => {
        &[$((concat!("fonts/", $name), include_bytes!(concat!("../assets/fonts/", $name)) as &[u8])),+]
    };
}

const FONTS: &[(&str, &[u8])] = fonts!(
    "IBMPlexSans-Regular.ttf",
    "IBMPlexSans-Medium.ttf",
    "IBMPlexSans-SemiBold.ttf",
    "IBMPlexMono-Regular.ttf",
    "IBMPlexMono-Medium.ttf",
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(FONTS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FONTS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

pub fn load_fonts(cx: &mut App) -> Result<()> {
    cx.text_system().add_fonts(
        FONTS
            .iter()
            .map(|(_, bytes)| Cow::Borrowed(*bytes))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_contain_all_five_truetype_faces() {
        let files = Assets.list("fonts/").unwrap();
        assert_eq!(files.len(), 5);
        for name in files {
            let file = Assets.load(&name).unwrap().unwrap();
            assert!(file.starts_with(&[0, 1, 0, 0]));
            assert!(file.len() > 100_000);
        }
    }
}
