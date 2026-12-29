use smooth_shapes::color::{rgb, Color};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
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
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
};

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
    pub fn dip_size_with_ui(&self, ui_scale: f32) -> (f32, f32) {
        let eff = (self.scale * ui_scale).clamp(0.75, 4.5);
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

pub fn monitor_primary() -> MonitorInfo {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        monitor_info_from_hmonitor(mon, None)
    }
}

#[allow(dead_code)]
pub fn monitor_by_id(id: isize) -> Option<MonitorInfo> {
    if id == 0 {
        return None;
    }
    unsafe {
        let mon = HMONITOR(id as *mut _);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        if GetMonitorInfoW(mon, &mut info).as_bool() {
            Some(monitor_info_from_hmonitor(mon, None))
        } else {
            None
        }
    }
}

#[allow(dead_code)]
pub fn monitor_under_cursor() -> MonitorInfo {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        monitor_info_from_hmonitor(mon, None)
    }
}

pub fn monitor_for_window(h: isize) -> MonitorInfo {
    unsafe {
        let hw = hwnd(h);
        let mon = windows::Win32::Graphics::Gdi::MonitorFromWindow(hw, MONITOR_DEFAULTTONEAREST);
        let dpi = GetDpiForWindow(hw);
        let mut info = monitor_info_from_hmonitor(mon, (dpi > 0).then_some(dpi));
        let mut rc = RECT::default();
        if GetClientRect(hw, &mut rc).is_ok()
            && rc.right - rc.left >= 640
            && rc.bottom - rc.top >= 460
        {
            info.w = rc.right - rc.left;
            info.h = rc.bottom - rc.top;
        }
        info
    }
}

unsafe fn monitor_info_from_hmonitor(mon: HMONITOR, dpi_override: Option<u32>) -> MonitorInfo {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    if GetMonitorInfoW(mon, &mut info).as_bool() {
        let dpi = match dpi_override {
            Some(d) => d,
            None => {
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                dpi_x
            }
        };
        let scale = (dpi as f32 / 96.0).clamp(1.0, 3.5);
        MonitorInfo {
            id: mon.0 as isize,
            x: info.rcMonitor.left,
            y: info.rcMonitor.top,
            w: (info.rcMonitor.right - info.rcMonitor.left).max(640),
            h: (info.rcMonitor.bottom - info.rcMonitor.top).max(460),
            work: (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            ),
            scale,
        }
    } else {
        MonitorInfo {
            id: mon.0 as isize,
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
            work: (0, 0, 1920, 1040),
            scale: 1.0,
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("SMOOTHDECK_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("SmoothDeck")))
        .unwrap_or_else(|| std::env::temp_dir().join("SmoothDeck"));
    let _ = fs::create_dir_all(base.join("icons"));
    let _ = fs::create_dir_all(base.join("backgrounds"));
    base
}

pub fn board_path() -> PathBuf {
    data_dir().join("board.json")
}

pub fn icons_dir() -> PathBuf {
    data_dir().join("icons")
}

pub fn backgrounds_dir() -> PathBuf {
    data_dir().join("backgrounds")
}

pub fn copy_to_backgrounds(src: &Path) -> std::io::Result<PathBuf> {
    let dir = backgrounds_dir();
    fs::create_dir_all(&dir)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("background");
    let dst = dir.join(format!("{ts}-{name}"));
    fs::copy(src, &dst)?;
    Ok(dst)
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
