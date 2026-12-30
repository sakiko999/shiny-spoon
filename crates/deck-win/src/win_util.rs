use smooth_shapes::color::{rgb, Color};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorInfo {
    pub id: isize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Work area `(left, top, right, bottom)` in physical screen pixels.
    pub work: (i32, i32, i32, i32),
    pub scale: f32,
}

impl MonitorInfo {
    fn measured(id: isize, bounds: RECT, work: RECT, dpi: u32) -> Option<Self> {
        let w = bounds.right.checked_sub(bounds.left)?;
        let h = bounds.bottom.checked_sub(bounds.top)?;
        if id == 0 || w <= 0 || h <= 0 || dpi == 0 {
            return None;
        }
        Some(Self {
            id,
            x: bounds.left,
            y: bounds.top,
            w,
            h,
            work: (work.left, work.top, work.right, work.bottom),
            scale: dpi as f32 / 96.0,
        })
    }

    pub fn taskbar_height(&self, offset_px: i32) -> i32 {
        self.h.saturating_sub(offset_px.max(0)).max(1)
    }

    pub fn needs_relayout(&self, next: &Self, trial: bool) -> bool {
        // Ignore AppBar work-area changes caused by our own reservation.
        let old = Self {
            work: next.work,
            ..*self
        };
        old != *next || (trial && self.work.3 != next.work.3)
    }

    /// Keep the minimum logical canvas inside the measured physical surface.
    /// In trial mode the taskbar surface can be shorter than the desktop.
    pub fn effective_scale(&self, ui_scale: f32) -> f32 {
        use deck_core::layout::{MIN_VIEW_HEIGHT, MIN_VIEW_WIDTH};
        (self.scale * ui_scale)
            .clamp(0.75, 4.5)
            .min(self.w.max(1) as f32 / MIN_VIEW_WIDTH)
            .min(self.h.max(1) as f32 / MIN_VIEW_HEIGHT)
    }

    pub fn dip_size_with_ui(&self, ui_scale: f32) -> (f32, f32) {
        let eff = self.effective_scale(ui_scale);
        (self.w as f32 / eff, self.h as f32 / eff)
    }
}

pub fn hwnd(id: isize) -> HWND {
    HWND(id as *mut _)
}

pub fn hwnd_id(h: HWND) -> isize {
    h.0 as isize
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len));
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub fn monitor_primary() -> Option<MonitorInfo> {
    let mon = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    monitor_info_from_hmonitor(mon, None)
}

pub fn monitor_for_window(h: isize) -> Option<MonitorInfo> {
    let hw = hwnd(h);
    let mon = unsafe { MonitorFromWindow(hw, MONITOR_DEFAULTTONEAREST) };
    // The client rect may still have the size of a disconnected display.
    monitor_info_from_hmonitor(mon, Some(hw))
}

pub(crate) fn monitor_info_from_hmonitor(
    mon: HMONITOR,
    fallback: Option<HWND>,
) -> Option<MonitorInfo> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (0, 0);
    unsafe {
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() || dpi == 0 {
            dpi = GetDpiForWindow(fallback?);
        }
    }
    MonitorInfo::measured(mon.0 as isize, info.rcMonitor, info.rcWork, dpi)
}

pub fn default_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("SmoothDeck")
}

/// Resolve a relative override once, before the first profile lock or dialog.
/// Looking up an instance should not create any files.
pub fn profile_dir() -> &'static Path {
    static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
        let path = std::env::var_os("SMOOTHDECK_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_data_dir);
        std::path::absolute(&path).unwrap_or(path)
    });
    &ROOT
}

pub fn data_dir() -> PathBuf {
    let base = profile_dir().to_path_buf();
    let _ = fs::create_dir_all(base.join("icons"));
    let _ = fs::create_dir_all(base.join("backgrounds"));
    base
}

pub fn board_path() -> PathBuf {
    profile_dir().join("board.json")
}

pub fn icons_dir() -> PathBuf {
    data_dir().join("icons")
}

pub fn backgrounds_dir() -> PathBuf {
    data_dir().join("backgrounds")
}

fn reg_read_u32(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from(subkey), Some(0), KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut kind = REG_DWORD;
        let ok = RegQueryValueExW(
            hkey,
            &HSTRING::from(value),
            None,
            Some(&mut kind),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        (ok && kind == REG_DWORD).then_some(data)
    }
}

pub fn system_dark_theme() -> bool {
    // 0 = Dark, 1 = Light
    reg_read_u32(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
    .map(|v| v == 0)
    .unwrap_or(true)
}

pub fn transparency_enabled() -> bool {
    reg_read_u32(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "EnableTransparency",
    )
    .map(|v| v != 0)
    .unwrap_or(true)
}

/// Reads Windows 11 Accessibility "Text size" (`TextScaleFactor`, 100..=225 -> `1.0..=2.25`).
pub fn text_scale_factor() -> f32 {
    reg_read_u32(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Accessibility",
        "TextScaleFactor",
    )
    .map(|v| (v.clamp(100, 225) as f32) / 100.0)
    .unwrap_or(1.0)
}

/// Reads Windows DWM `AccentColor` (stored in ABGR byte order), falling back to soft sky blue.
pub fn system_accent_color() -> Color {
    let Some(abgr) = reg_read_u32(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\DWM",
        "AccentColor",
    ) else {
        return rgb(0x60A5FA);
    };
    let r = (abgr & 0xff) as f32 / 255.0;
    let g = ((abgr >> 8) & 0xff) as f32 / 255.0;
    let b = ((abgr >> 16) & 0xff) as f32 / 255.0;
    Color { r, g, b, a: 1.0 }
}

pub fn reduced_motion() -> bool {
    unsafe {
        let mut enabled = 1i32;
        if SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut i32 as *mut _),
            Default::default(),
        )
        .is_ok()
        {
            enabled == 0
        } else {
            false
        }
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "SmoothDeck";

pub fn startup_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            &HSTRING::from(RUN_VALUE),
            None,
            None,
            None,
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && size > 0
    }
}

pub fn set_startup(enable: bool) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return false;
        }
        let ok = if enable {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\"", exe.to_string_lossy());
                let w = wide(&cmd);
                let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
                RegSetValueExW(
                    hkey,
                    &HSTRING::from(RUN_VALUE),
                    Some(0),
                    REG_SZ,
                    Some(bytes),
                )
                .is_ok()
            } else {
                false
            }
        } else {
            RegDeleteValueW(hkey, w!("SmoothDeck")).is_ok()
        };
        let _ = RegCloseKey(hkey);
        ok
    }
}

/// Show native Windows file chooser dialog.
/// `filter_pairs`: e.g. `&[("Images", "*.png;*.jpg;*.jpeg;*.webp;*.bmp"), ("All Files", "*.*")]`
pub fn open_file_dialog(
    owner: isize,
    title: &str,
    filter_pairs: &[(&str, &str)],
) -> Option<PathBuf> {
    let mut filter: Vec<u16> = Vec::new();
    for (desc, pattern) in filter_pairs {
        filter.extend(desc.encode_utf16());
        filter.push(0);
        filter.extend(pattern.encode_utf16());
        filter.push(0);
    }
    filter.push(0);

    let title_w = wide(title);
    let mut buf = vec![0u16; 1024];

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd(owner),
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: windows::core::PCWSTR(title_w.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]);
            (!s.is_empty()).then(|| PathBuf::from(s))
        } else {
            None
        }
    }
}

pub fn save_json_dialog(owner: isize, title: &str, default_name: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{GetSaveFileNameW, OFN_PATHMUSTEXIST};
    let mut filename = wide(default_name);
    filename.resize(32768, 0);
    let title = wide(title);
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd(owner),
        lpstrFile: PWSTR(filename.as_mut_ptr()),
        nMaxFile: filename.len() as u32,
        lpstrTitle: windows::core::PCWSTR(title.as_ptr()),
        lpstrDefExt: windows::core::w!("json"),
        lpstrFilter: windows::core::w!("JSON\0*.json\0"),
        Flags: OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let end = filename.iter().position(|c| *c == 0)?;
    Some(PathBuf::from(String::from_utf16(&filename[..end]).ok()?))
}

pub fn file_uri(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let mut encoded = String::with_capacity(norm.len() + 16);
    encoded.push_str("file:///");
    for b in norm.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'/' | b':' => {
                encoded.push(b as char);
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    encoded
}

pub fn _unused_colorref(_: COLORREF) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> RECT {
        RECT {
            left: -480,
            top: -90,
            right: 0,
            bottom: 310,
        }
    }

    #[test]
    fn monitor_queries_keep_true_extents_and_reject_transient_invalid_metrics() {
        let rect = bounds();
        let screen = MonitorInfo::measured(1, rect, rect, 216).unwrap();
        assert_eq!(
            (screen.x, screen.y, screen.w, screen.h),
            (-480, -90, 480, 400)
        );
        assert_eq!(screen.scale, 2.25);
        assert_eq!(screen.taskbar_height(64), 336);
        assert_eq!(screen.taskbar_height(-10), 400);
        assert_eq!(screen.taskbar_height(500), 1);
        assert!(MonitorInfo::measured(0, rect, rect, 96).is_none());
        assert!(MonitorInfo::measured(1, RECT::default(), rect, 96).is_none());
        assert!(MonitorInfo::measured(1, rect, rect, 0).is_none());
        assert!(MonitorInfo::measured(
            1,
            RECT {
                left: i32::MIN,
                ..rect
            },
            rect,
            96
        )
        .is_none());
    }

    #[test]
    fn high_dpi_still_exposes_the_whole_desktop_and_taskbar() {
        let mut m = MonitorInfo::measured(1, bounds(), bounds(), 216).unwrap();
        for (width, height) in [
            (480, 400),
            (800, 480),
            (1024, 768),
            (1280, 720),
            (1920, 1080),
            (3840, 2160),
        ] {
            m.w = width;
            m.h = height;
            for ui in [0.75, 1., 1.25, 1.5] {
                let (w, h) = m.dip_size_with_ui(ui);
                assert!(
                    w + 0.001 >= 640. && h + 0.001 >= 460.,
                    "{width}x{height} at {ui}: {w}x{h}"
                );
                if width == 3840 {
                    assert!((w * m.scale * ui - width as f32).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn changing_primary_or_dpi_relayouts_but_our_own_appbar_does_not() {
        let rect = bounds();
        let screen = MonitorInfo::measured(1, rect, rect, 144).unwrap();
        assert!(!screen.needs_relayout(&screen, true));
        for next in [
            MonitorInfo { id: 2, ..screen },
            MonitorInfo {
                scale: 2.25,
                ..screen
            },
            MonitorInfo { x: 0, ..screen },
            MonitorInfo { h: 1080, ..screen },
        ] {
            assert!(screen.needs_relayout(&next, false));
            assert!(screen.needs_relayout(&next, true));
        }
        let mut changed_work = screen;
        changed_work.work.3 -= 64;
        assert!(screen.needs_relayout(&changed_work, true));
        assert!(!screen.needs_relayout(&changed_work, false));
    }
}
