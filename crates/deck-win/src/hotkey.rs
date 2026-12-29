use crate::win_util::hwnd;
use deck_core::model::{HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_SHIFT};
use deck_core::store::format_hotkey;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};

pub const HOTKEY_ID: i32 = 1;
pub const ALTERNATE_ID: i32 = 2;
pub const EXIT_HOTKEY_ID: i32 = 3;
const EXIT_SHORTCUT: HotkeySpec = HotkeySpec {
    modifiers: MOD_CONTROL | MOD_ALT | MOD_SHIFT,
    vk: b'Q' as u32,
};

fn claim(host: isize, id: i32, spec: HotkeySpec) -> Result<(), String> {
    let mods = HOT_KEY_MODIFIERS(spec.modifiers | MOD_NOREPEAT.0);
    unsafe { RegisterHotKey(Some(hwnd(host)), id, mods, spec.vk) }.map_err(|error| {
        format!(
            "Could not register {}. {}",
            format_hotkey(spec),
            error.message()
        )
    })
}

/// Acquire the new key under a spare ID before giving up the old one.
fn replace_overlay(
    active: &mut Option<(i32, HotkeySpec)>,
    spec: HotkeySpec,
    claim_new: impl FnOnce(i32) -> Result<(), String>,
) -> Result<Option<i32>, String> {
    if active.is_some_and(|(_, current)| current == spec) {
        return Ok(None);
    }
    if spec == EXIT_SHORTCUT {
        return Err("This shortcut is reserved for restoring Explorer.".into());
    }
    let id = if matches!(active, Some((HOTKEY_ID, _))) {
        ALTERNATE_ID
    } else {
        HOTKEY_ID
    };
    claim_new(id)?;
    Ok(active.replace((id, spec)).map(|(old, _)| old))
}

pub struct HotkeyManager {
    host: isize,
    active: Option<(i32, HotkeySpec)>,
    exit_registered: bool,
}

impl HotkeyManager {
    pub fn new(host: isize) -> Self {
        Self {
            host,
            active: None,
            exit_registered: false,
        }
    }

    pub fn register_exit(&mut self) -> Result<(), String> {
        if !self.exit_registered {
            claim(self.host, EXIT_HOTKEY_ID, EXIT_SHORTCUT)?;
            self.exit_registered = true;
        }
        Ok(())
    }

    pub fn register(&mut self, spec: HotkeySpec) -> Result<(), String> {
        let old = replace_overlay(&mut self.active, spec, |id| claim(self.host, id, spec))?;
        if let Some(id) = old {
            self.release(id);
        }
        Ok(())
    }

    fn release(&self, id: i32) {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd(self.host)), id);
        }
    }

    pub fn unregister(&mut self) {
        if let Some((id, _)) = self.active.take() {
            self.release(id);
        }
        if std::mem::take(&mut self.exit_registered) {
            self.release(EXIT_HOTKEY_ID);
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.unregister();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_keeps_old_overlay_and_never_claims_exit_for_overlay() {
        let mut active = Some((HOTKEY_ID, HotkeySpec::default()));
        let initial = active;
        let other = HotkeySpec::presets()[1];
        assert!(replace_overlay(&mut active, other, |id| {
            assert_eq!(id, ALTERNATE_ID);
            Err("held by the system".into())
        })
        .is_err());
        assert_eq!(active, initial);
        assert!(replace_overlay(&mut active, EXIT_SHORTCUT, |_| panic!()).is_err());
        assert_eq!(active, initial);
        assert!(!HotkeySpec::presets().contains(&EXIT_SHORTCUT));
    }

    #[test]
    fn changing_and_repeating_shortcuts_only_releases_prior_overlay() {
        let mut active = None;
        let mut previous = None;
        for spec in HotkeySpec::presets() {
            let old = replace_overlay(&mut active, *spec, |id| {
                assert_ne!(Some(id), previous);
                assert_ne!(id, EXIT_HOTKEY_ID);
                Ok(())
            })
            .unwrap();
            assert_eq!(old, previous);
            previous = active.map(|(id, _)| id);
            assert_eq!(replace_overlay(&mut active, *spec, |_| panic!()), Ok(None));
        }
    }
}
