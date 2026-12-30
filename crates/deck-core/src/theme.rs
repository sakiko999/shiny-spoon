//! Portable, declarative appearance preferences. The persisted active and
//! previous themes always move together as one atomic document.
use crate::document::{export_new, invalid, read};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const THEME_LIMIT: usize = 16 * 1024;
const STATE_LIMIT: usize = THEME_LIMIT * 3;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMotion {
    System,
    Reduced,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    version: u32,
    accent: Option<String>,
    text_percent: u16,
    spacing_percent: u16,
    motion: ThemeMotion,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            version: 1,
            accent: None,
            text_percent: 100,
            spacing_percent: 100,
            motion: ThemeMotion::System,
        }
    }
}
impl Theme {
    fn validate(&self) -> io::Result<()> {
        if self.version != 1 {
            return Err(invalid("Unsupported theme version"));
        }
        if self.accent.as_ref().is_some_and(|s| {
            !s.strip_prefix('#')
                .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        }) {
            return Err(invalid("Accent must be null or #RRGGBB"));
        }
        if !(100..=225).contains(&self.text_percent) || !(80..=125).contains(&self.spacing_percent)
        {
            return Err(invalid("Expected text 100–225% and spacing 80–125%"));
        }
        Ok(())
    }

    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > THEME_LIMIT {
            return Err(invalid("Theme exceeds 16 KiB"));
        }
        let doc: Self =
            serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn accent(&self) -> Option<u32> {
        u32::from_str_radix(self.accent.as_deref()?.strip_prefix('#')?, 16).ok()
    }
    pub fn spacing_percent(&self) -> u16 {
        self.spacing_percent
    }
    pub fn text_scale(&self, system: f32) -> f32 {
        (self.text_percent as f32 / 100.)
            .max(system)
            .clamp(1., 2.25)
    }
    pub fn motion(&self) -> ThemeMotion {
        self.motion
    }
    pub fn reduced_motion(&self, system: bool) -> bool {
        system || self.motion == ThemeMotion::Reduced
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    active: Theme,
    previous: Option<Theme>,
}

pub struct ThemeFile {
    path: PathBuf,
    original: Option<Vec<u8>>,
    state: State,
}

impl ThemeFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        let original = read(path, STATE_LIMIT)?;
        let state: State = match &original {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => State::default(),
        };
        state.active.validate()?;
        if let Some(t) = &state.previous {
            t.validate()?;
        }
        Ok(Self {
            path: path.into(),
            original,
            state,
        })
    }
    pub fn active(&self) -> &Theme {
        &self.state.active
    }

    fn replace(&mut self, theme: Theme) -> io::Result<()> {
        theme.validate()?;
        let next = State {
            active: theme,
            previous: Some(self.state.active.clone()),
        };
        let bytes = serde_json::to_vec_pretty(&next)?;
        if bytes.len() > STATE_LIMIT {
            return Err(invalid("Theme state too large"));
        }
        if read(&self.path, STATE_LIMIT)? != self.original {
            return Err(invalid(
                "Theme was changed externally, reload before editing",
            ));
        }
        if next.active == self.state.active {
            return Ok(());
        }
        crate::store::write_atomic(&self.path, &bytes)?;
        self.state = next;
        self.original = Some(bytes);
        Ok(())
    }

    pub fn import(&mut self, path: &Path) -> io::Result<()> {
        let bytes = read(path, THEME_LIMIT)?.ok_or(io::ErrorKind::NotFound)?;
        self.replace(Theme::parse(&bytes)?)
    }
    pub fn export(&self, path: &Path) -> io::Result<()> {
        if path == self.path {
            return Err(invalid("Choose a different theme export destination"));
        }
        export_new(path, &serde_json::to_vec_pretty(&self.state.active)?)
    }
    pub fn restore(&mut self) -> io::Result<()> {
        let previous = self
            .state
            .previous
            .clone()
            .ok_or_else(|| invalid("No previous theme"))?;
        self.replace(previous)
    }
    pub fn reset(&mut self) -> io::Result<()> {
        self.replace(Theme::default())
    }
}
