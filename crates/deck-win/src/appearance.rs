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
    pub contrast: Option<SystemContrast>,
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
            contrast: None,
        }
        .apply_contrast(system_contrast())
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
        if !self.transparent {
            pal.solid = pal.solid.alpha(1.);
            pal.tint = (pal.solid, pal.solid);
        }
        if let Some(hc) = self.contrast {
            pal.text = hc.text;
            pal.dim = hc.text;
            pal.faint = hc.text;
            pal.on_accent = hc.selected_text;
            pal.line = hc.text;
            pal.rim = hc.text;
            pal.solid = hc.canvas;
            pal.card = hc.canvas;
            pal.well = hc.canvas;
            pal.track = hc.canvas;
            pal.raised = hc.canvas;
            pal.glow = hc.text.alpha(0.15);
            pal.tint = (hc.canvas, hc.canvas);
            pal.good = hc.text;
            pal.warn = hc.text;
            pal.bad = hc.text;
        }
        pal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemContrast {
    pub canvas: Color,
    pub text: Color,
    pub selection: Color,
    pub selected_text: Color,
}

fn colorref(value: u32) -> Color {
    rgb((value & 0xff) << 16 | (value & 0xff00) | ((value >> 16) & 0xff))
}

fn system_contrast() -> Option<SystemContrast> {
    use windows::Win32::Graphics::Gdi::{
        GetSysColor, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    };
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST};
    let mut state = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            state.cbSize,
            Some((&mut state as *mut HIGHCONTRASTW).cast()),
            Default::default(),
        )
        .ok()?;
        if !state.dwFlags.contains(HCF_HIGHCONTRASTON) {
            return None;
        }
        Some(SystemContrast {
            canvas: colorref(GetSysColor(COLOR_WINDOW)),
            text: colorref(GetSysColor(COLOR_WINDOWTEXT)),
            selection: colorref(GetSysColor(COLOR_HIGHLIGHT)),
            selected_text: colorref(GetSysColor(COLOR_HIGHLIGHTTEXT)),
        })
    }
}

impl Appearance {
    fn apply_contrast(mut self, policy: Option<SystemContrast>) -> Self {
        if let Some(colors) = policy {
            self.contrast = Some(colors);
            self.transparent = false;
            self.reduced = true;
            self.dark = colors.canvas.luminance() < colors.text.luminance();
            self.accent = colors.selection;
        }
        self
    }

    pub fn fixed_canvas(self, kind: &deck_core::BackgroundKind) -> Option<Color> {
        use deck_core::BackgroundKind::*;
        if let Some(colors) = self.contrast {
            return Some(colors.canvas);
        }
        let freeze = match kind {
            CustomImage { .. } => false,
            FrostedGlass | LiveDesktopBlur => !self.transparent,
            BuiltinShader(_) | CustomVideo { .. } | CustomShader { .. } | CustomModel3D { .. } => {
                self.reduced
            }
        };
        freeze.then(|| self.palette(false).solid)
    }

    pub fn wallpaper_tone(self, kind: &deck_core::BackgroundKind) -> crate::text::LabelTone {
        use crate::text::LabelTone;
        if self.fixed_canvas(kind).is_some() {
            LabelTone::for_card(self.dark)
        } else {
            LabelTone::for_wallpaper(kind, self.dark)
        }
    }
}

pub fn duration(motion: smooth_motion::Motion, ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(if motion.reduced { 0 } else { ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_contrast_overrides_custom_hues_and_keeps_a_static_readable_canvas() {
        use deck_core::{BackgroundKind, BuiltinPreset};
        assert_eq!(colorref(0x002aaaf0), rgb(0xf0aa2a));
        let effect = BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk);
        for dark in [true, false] {
            let colors = SystemContrast {
                canvas: if dark { Color::BLACK } else { Color::WHITE },
                text: if dark { rgb(0xffff80) } else { rgb(0x132030) },
                selection: rgb(0x1836b0),
                selected_text: Color::WHITE,
            };
            let mut mode = Appearance {
                dark: !dark,
                accent: rgb(0xff0000),
                transparent: true,
                spacing: 110,
                reduced: false,
                contrast: None,
            };
            assert_eq!(mode.fixed_canvas(&effect), None);
            mode.reduced = true;
            assert!(mode.fixed_canvas(&effect).is_some());
            mode.reduced = false;
            let active = mode.apply_contrast(Some(colors));
            assert!(active.reduced && !active.transparent);
            assert_eq!(active.dark, dark);
            assert_eq!(active.fixed_canvas(&effect), Some(colors.canvas));
            assert_eq!(
                active.fixed_canvas(&BackgroundKind::FrostedGlass),
                Some(colors.canvas)
            );
            for popup in [false, true] {
                let palette = active.palette(popup);
                assert_eq!(palette.text, colors.text);
                assert_eq!(palette.dim, colors.text);
                assert_eq!(palette.solid, colors.canvas);
                assert_eq!(palette.on_accent, colors.selected_text);
                assert_eq!(palette.accent, colors.selection);
                assert_eq!(palette.tint, (colors.canvas, colors.canvas));
            }
            let reduced = deck_core::Settings::default().motion(true);
            assert_eq!(duration(reduced, 120), std::time::Duration::ZERO);
        }
    }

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
                    contrast: None,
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
