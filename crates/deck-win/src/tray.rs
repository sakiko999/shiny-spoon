use crate::win_util::hwnd;
use deck_core::model::{BackgroundKind, BuiltinPreset};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON, ICONINFO, MF_CHECKED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON, WM_APP,
};

pub const WM_TRAY: u32 = WM_APP + 10;
const TRAY_ID: u32 = 1;

pub const CMD_TOGGLE: usize = 1001;
pub const CMD_EDIT: usize = 1002;
pub const CMD_RESCAN: usize = 1003;
pub const CMD_STARTUP: usize = 1004;
pub const CMD_SETTINGS: usize = 1005;
pub const CMD_QUIT: usize = 1006;
pub const CMD_RESTORE_SHELL: usize = 1007;

pub const CMD_CARDS_SHOW: usize = 1030;
pub const CMD_CARDS_INSTALL: usize = 1031;
pub const CMD_CARDS_EXPORT: usize = 1032;
pub const CMD_CARDS_REMOVE: usize = 1033;

pub const CMD_WORKSPACE_PREVIEW: usize = 1020;
pub const CMD_WORKSPACE_CAPTURE: usize = 1021;
pub const CMD_WORKSPACE_RESTORE: usize = 1022;
pub const CMD_WORKSPACE_KEEP: usize = 1023;

pub const CMD_THEME_IMPORT: usize = 1010;
pub const CMD_THEME_EXPORT: usize = 1011;
pub const CMD_THEME_RESTORE: usize = 1012;
pub const CMD_THEME_RESET: usize = 1013;

pub const CMD_BG_GLASS: usize = 1099;
pub const CMD_BG_LIVE: usize = 1100;
pub const CMD_BG_AURORA: usize = 1101;
pub const CMD_BG_NEBULA: usize = 1102;
pub const CMD_BG_CYBER: usize = 1103;
pub const CMD_BG_CRYSTAL: usize = 1104;
pub const CMD_BG_STUDIO: usize = 1105;

// Explorer may have lost an existing icon or retained one across a lock.
// Never delete a working notification icon on an ambiguous response.
fn publish_icon(added: bool, mut send: impl FnMut(NOTIFY_ICON_MESSAGE) -> bool) -> bool {
    let commands = if added {
        [NIM_MODIFY, NIM_ADD]
    } else {
        [NIM_ADD, NIM_MODIFY]
    };
    send(commands[0]) || send(commands[1])
}

pub struct TrayIcon {
    host: isize,
    icon: HICON,
    tooltip: String,
    added: bool,
}

impl TrayIcon {
    pub fn new(host: isize, tooltip: &str) -> Self {
        let icon = create_tray_hicon();
        let mut tray = Self {
            host,
            icon,
            tooltip: tooltip.to_string(),
            added: false,
        };
        tray.refresh();
        tray
    }

    fn data(&self, tooltip: &str) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd(self.host),
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip: Vec<u16> = tooltip.encode_utf16().take(127).collect();
        for (i, c) in tip.iter().enumerate() {
            nid.szTip[i] = *c;
        }
        nid
    }

    pub fn refresh(&mut self) {
        let nid = self.data(&self.tooltip);
        self.added = publish_icon(self.added, |command| unsafe {
            Shell_NotifyIconW(command, &nid).as_bool()
        });
    }

    pub fn retry_if_missing(&mut self) {
        if !self.added {
            self.refresh();
        }
    }

    pub fn set_tooltip(&mut self, tooltip: &str) {
        self.tooltip = tooltip.to_string();
        self.refresh();
    }

    pub fn show_menu(&self, active_bg: &BackgroundKind, startup: bool) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE, w!("Toggle SmoothDeck"));
            let _ = SetMenuDefaultItem(menu, CMD_TOGGLE as u32, 0);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            if let Ok(bg_menu) = CreatePopupMenu() {
                let mark = |on: bool| {
                    if on {
                        MF_STRING | MF_CHECKED
                    } else {
                        MF_STRING | MF_UNCHECKED
                    }
                };
                let _ = AppendMenuW(
                    bg_menu,
                    mark(matches!(active_bg, BackgroundKind::FrostedGlass)),
                    CMD_BG_GLASS,
                    w!("Transparent Glass"),
                );
                let _ = AppendMenuW(
                    bg_menu,
                    mark(matches!(active_bg, BackgroundKind::LiveDesktopBlur)),
                    CMD_BG_LIVE,
                    w!("Deep Desktop Blur"),
                );
                for (cmd, preset) in [
                    (CMD_BG_AURORA, BuiltinPreset::AuroraSilk),
                    (CMD_BG_NEBULA, BuiltinPreset::LiquidNebula),
                    (CMD_BG_CYBER, BuiltinPreset::CyberGrid3D),
                    (CMD_BG_CRYSTAL, BuiltinPreset::CrystalWarp3D),
                ] {
                    let is_on =
                        matches!(active_bg, BackgroundKind::BuiltinShader(p) if *p == preset);
                    let _ = AppendMenuW(bg_menu, mark(is_on), cmd, &HSTRING::from(preset.label()));
                }
                let _ = AppendMenuW(bg_menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(
                    bg_menu,
                    MF_STRING,
                    CMD_BG_STUDIO,
                    w!("Open Background Studio..."),
                );
                let _ = AppendMenuW(menu, MF_POPUP, bg_menu.0 as usize, w!("Switch Background"));
            }

            let _ = AppendMenuW(menu, MF_STRING, CMD_EDIT, w!("Edit Desktop Layout"));
            let _ = AppendMenuW(menu, MF_STRING, CMD_RESCAN, w!("Rescan Installed Apps"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                if startup {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                },
                CMD_STARTUP,
                w!("Launch at Startup"),
            );
            if let Ok(cards) = CreatePopupMenu() {
                let _ = AppendMenuW(cards, MF_STRING, CMD_CARDS_SHOW, w!("Show cards\tF6"));
                let _ = AppendMenuW(cards, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(cards, MF_STRING, CMD_CARDS_INSTALL, w!("Install cards..."));
                let _ = AppendMenuW(cards, MF_STRING, CMD_CARDS_EXPORT, w!("Export cards..."));
                let _ = AppendMenuW(cards, MF_STRING, CMD_CARDS_REMOVE, w!("Remove cards..."));
                if AppendMenuW(menu, MF_POPUP, cards.0 as usize, w!("Cards")).is_err() {
                    let _ = DestroyMenu(cards);
                }
            }
            if let Ok(workspaces) = CreatePopupMenu() {
                let _ = AppendMenuW(
                    workspaces,
                    MF_STRING,
                    CMD_WORKSPACE_PREVIEW,
                    w!("Preview and apply..."),
                );
                let _ = AppendMenuW(
                    workspaces,
                    MF_STRING,
                    CMD_WORKSPACE_CAPTURE,
                    w!("Capture positions..."),
                );
                let _ = AppendMenuW(workspaces, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(
                    workspaces,
                    MF_STRING,
                    CMD_WORKSPACE_RESTORE,
                    w!("Restore positions..."),
                );
                let _ = AppendMenuW(
                    workspaces,
                    MF_STRING,
                    CMD_WORKSPACE_KEEP,
                    w!("Keep positions..."),
                );
                if AppendMenuW(menu, MF_POPUP, workspaces.0 as usize, w!("Workspaces")).is_err() {
                    let _ = DestroyMenu(workspaces);
                }
            }
            if let Ok(themes) = CreatePopupMenu() {
                let _ = AppendMenuW(themes, MF_STRING, CMD_THEME_IMPORT, w!("Import theme..."));
                let _ = AppendMenuW(themes, MF_STRING, CMD_THEME_EXPORT, w!("Export theme..."));
                let _ = AppendMenuW(themes, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(
                    themes,
                    MF_STRING,
                    CMD_THEME_RESTORE,
                    w!("Restore previous theme"),
                );
                let _ = AppendMenuW(themes, MF_STRING, CMD_THEME_RESET, w!("Use defaults"));
                if AppendMenuW(menu, MF_POPUP, themes.0 as usize, w!("Themes")).is_err() {
                    let _ = DestroyMenu(themes);
                }
            }
            let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS, w!("Settings..."));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RESTORE_SHELL,
                w!("Restore Native Desktop & Taskbar"),
            );
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit SmoothDeck"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd(self.host));
            let _ = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                hwnd(self.host),
                None,
            );
            let _ = DestroyMenu(menu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = self.data("");
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// Programmatically paints a crisp 32×32 ARGB rounded 2×2 glossy icon grid.
fn create_tray_hicon() -> HICON {
    const N: i32 = 32;
    let mut pixels = vec![0u8; (N * N * 4) as usize];

    let rounded_sdf = |x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32| -> f32 {
        let px = (x - cx).abs() - hw + r;
        let py = (y - cy).abs() - hh + r;
        px.max(0.0).hypot(py.max(0.0)) + px.max(py).min(0.0) - r
    };

    let tiles = [
        (10.0f32, 10.0f32, [0x4f, 0x8c, 0xff]),
        (22.0f32, 10.0f32, [0x22, 0xd3, 0xee]),
        (10.0f32, 22.0f32, [0xa8, 0x55, 0xf7]),
        (22.0f32, 22.0f32, [0x34, 0xd3, 0x99]),
    ];

    for y in 0..N {
        for x in 0..N {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Subtle dark glass backing plate
            let bg_d = rounded_sdf(fx, fy, 16.0, 16.0, 15.0, 15.0, 7.5);
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            let mut a = (0.5 - bg_d).clamp(0.0, 1.0);
            if a > 0.0 {
                r = 18.0;
                g = 22.0;
                b = 34.0;
                a *= 0.94;
            }
            for &(cx, cy, rgb) in &tiles {
                let d = rounded_sdf(fx, fy, cx, cy, 4.4, 4.4, 2.0);
                let ta = (0.5 - d).clamp(0.0, 1.0);
                if ta > 0.0 {
                    let sheen = 1.0 + ((10.0 - (fy - cy)) * 0.025).clamp(-0.1, 0.25);
                    let tr = (rgb[0] as f32 * sheen).min(255.0);
                    let tg = (rgb[1] as f32 * sheen).min(255.0);
                    let tb = (rgb[2] as f32 * sheen).min(255.0);
                    r = r * (1.0 - ta) + tr * ta;
                    g = g * (1.0 - ta) + tg * ta;
                    b = b * (1.0 - ta) + tb * ta;
                    a = a.max(ta);
                }
            }
            let idx = ((y * N + x) * 4) as usize;
            // DIB top-down BGRA
            pixels[idx] = (b * a).clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = (g * a).clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = (r * a).clamp(0.0, 255.0) as u8;
            pixels[idx + 3] = (a * 255.0).clamp(0.0, 255.0) as u8;
        }
    }

    unsafe {
        let hdc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(color_bmp) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            ReleaseDC(None, hdc);
            return HICON::default();
        };
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        }
        let mask_bmp = CreateBitmap(N, N, 1, 1, None);
        ReleaseDC(None, hdc);

        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        hicon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_retries_on_a_lost_shell_without_duplicate_adds() {
        let mut calls = Vec::new();
        let mut attempt = |present, available, exists| {
            publish_icon(present, |command| {
                calls.push(command);
                available && (command == NIM_MODIFY) == exists
            })
        };
        let first = attempt(false, true, false);
        assert!(first);
        let restarting = attempt(first, false, false);
        assert!(!restarting);
        let recovered = attempt(restarting, true, false);
        assert!(recovered);
        assert!(attempt(recovered, true, true));
        assert!(attempt(recovered, true, false));
        assert_eq!(
            calls,
            [NIM_ADD, NIM_MODIFY, NIM_ADD, NIM_ADD, NIM_MODIFY, NIM_MODIFY, NIM_ADD]
        );
    }
}
