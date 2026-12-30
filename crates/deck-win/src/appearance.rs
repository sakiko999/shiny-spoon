//! Resolve system policy and user preferences once for all desktop surfaces.
use crate::win_util::{
    reduced_motion, system_accent_color, system_dark_theme, transparency_enabled,
};
use deck_core::{theme::Theme, ThemeMode};
use smooth_shapes::color::{rgb, Color, Palette};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub dark: bool,
    pub accent: Color,
    pub transparent: bool,
    pub spacing: u16,
    pub reduced: bool,
}

impl Appearance {
    pub fn current(mode: ThemeMode, theme: &Theme) -> Self {
        let dark = match mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => system_dark_theme(),
        };
        Self {
            dark,
            accent: theme.accent().map(rgb).unwrap_or_else(system_accent_color),
            transparent: transparency_enabled(),
            spacing: theme.spacing_percent(),
            reduced: theme.reduced_motion(reduced_motion()),
        }
    }

    pub fn palette(self, popup: bool) -> Palette {
        let mut pal = Palette::new(self.dark, self.accent, if popup { 0.86 } else { 0.72 });
        // Keep imported RGB values exact on both light and dark surfaces.
        pal.accent = self.accent;
        pal.on_accent = if self.accent.contrast(Color::BLACK) > self.accent.contrast(Color::WHITE) {
            Color::BLACK
        } else {
            Color::WHITE
        };
        pal.rim = Color::WHITE.alpha(match (popup, self.dark) {
            (true, true) => 0.24,
            (true, false) => 0.88,
            (false, true) => 0.22,
            (false, false) => 0.85,
        });
        pal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_and_legible_foregrounds_agree_on_both_surfaces() {
        for dark in [true, false] {
            for accent in [0, 0xfefefe, 0x007bc0, 0x47aa90, 0x5780f8, 0xffcc55] {
                let mode = Appearance {
                    dark,
                    accent: rgb(accent),
                    transparent: true,
                    spacing: 100,
                    reduced: false,
                };
                let primary = mode.palette(false);
                let pop = mode.palette(true);
                assert_eq!(primary.accent, mode.accent);
                assert_eq!(primary.accent, pop.accent);
                assert_eq!(primary.text, pop.text);
                assert!(primary.accent.contrast(primary.on_accent) >= 4.5);
            }
        }
    }
}
