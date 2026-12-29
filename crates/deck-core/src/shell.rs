//! On-disk Explorer recovery protocol. The Windows shell worker serializes
//! mutations. Never manufacture a snapshot when an existing record is unreadable.
use crate::store::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

pub const STATE_FILE_NAME: &str = "native_shell_state.json";

/// A fresh snapshot when starting or re-enabling taskbar replacement.
pub struct TaskbarSnapshot {
    pub state: u32,
    pub visibility: BTreeMap<String, bool>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellJournal {
    pub taskbar_state: u32,
    pub taskbar_hidden: bool,
    pub desktop_icons_hidden: bool,
    pub desktop_icons_were_visible: bool,
    // Releases before 0.4 recorded only the four fields above.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    taskbar_visibility: BTreeMap<String, bool>,
}

impl ShellJournal {
    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        let data = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let journal: Self = serde_json::from_slice(&data)
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
        journal.validate()?;
        Ok(Some(journal))
    }

    fn validate(&self) -> io::Result<()> {
        // ABM_GETSTATE returns a combination of ABS_AUTOHIDE and ABS_ALWAYSONTOP.
        if self.taskbar_state & !3 != 0 || !(self.taskbar_hidden || self.desktop_icons_hidden) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "invalid shell recovery state",
            ));
        }
        Ok(())
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_atomic(path, &data)
    }

    /// The caller may hide a surface only after this succeeds. Repeated events
    /// must not replace the pre-takeover snapshot with already-hidden state.
    pub fn prepare(
        path: &Path,
        taskbar: Option<TaskbarSnapshot>,
        icons_visible: Option<bool>,
    ) -> io::Result<Self> {
        let mut journal = Self::read(path)?.unwrap_or_else(|| Self {
            taskbar_state: 0,
            taskbar_hidden: false,
            desktop_icons_hidden: false,
            desktop_icons_were_visible: true,
            taskbar_visibility: BTreeMap::new(),
        });
        if let Some(snapshot) = taskbar.filter(|_| !journal.taskbar_hidden) {
            journal.taskbar_state = snapshot.state;
            journal.taskbar_visibility = snapshot.visibility;
            journal.taskbar_hidden = true;
        }
        if let Some(visible) = icons_visible.filter(|_| !journal.desktop_icons_hidden) {
            journal.desktop_icons_were_visible = visible;
            journal.desktop_icons_hidden = true;
        }
        journal.write(path)?;
        Ok(journal)
    }

    /// A newly attached monitor or a legacy record defaults to a visible bar.
    pub fn taskbar_was_visible(&self, device: &str) -> bool {
        self.taskbar_visibility.get(device).copied().unwrap_or(true)
    }

    /// Clear only surfaces verified by the caller. A stale observation cannot
    /// complete another worker's updated claim.
    pub fn finish(
        mut self,
        path: &Path,
        taskbar_restored: bool,
        icons_restored: bool,
    ) -> io::Result<()> {
        if Self::read(path)?.as_ref() != Some(&self) {
            return Err(io::Error::other("shell recovery record changed"));
        }
        if taskbar_restored {
            self.taskbar_hidden = false;
            self.taskbar_visibility.clear();
        }
        if icons_restored {
            self.desktop_icons_hidden = false;
        }
        if !self.taskbar_hidden && !self.desktop_icons_hidden {
            fs::remove_file(path)
        } else if taskbar_restored || icons_restored {
            self.write(path)
        } else {
            Ok(())
        }
    }
}
