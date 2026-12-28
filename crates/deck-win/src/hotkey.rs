use crate::win_util::hwnd;
use deck_core::model::HotkeySpec;
use deck_core::store::format_hotkey;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};

pub const HOTKEY_ID: i32 = 1;

pub struct HotkeyManager {
    host: isize,
    active: Option<HotkeySpec>,
}

impl HotkeyManager {
    pub fn new(host: isize) -> Self {
        Self { host, active: None }
    }

    pub fn register(&mut self, spec: HotkeySpec) -> Result<(), String> {
        self.unregister();
        let mods = HOT_KEY_MODIFIERS(spec.modifiers | MOD_NOREPEAT.0);
        let res = unsafe { RegisterHotKey(Some(hwnd(self.host)), HOTKEY_ID, mods, spec.vk) };
        match res {
            Ok(()) => {
                self.active = Some(spec);
                Ok(())
            }
            Err(e) => Err(format!(
                "Could not register {}: {}",
                format_hotkey(spec),
                e.message()
            )),
        }
    }

    pub fn unregister(&mut self) {
        if self.active.take().is_some() {
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd(self.host)), HOTKEY_ID);
            }
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.unregister();
    }
}
