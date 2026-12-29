//! Two-window click-through Glass Taskbar host.
//!
//! Splits rendering and pointer hit-testing across two paired topmost windows:
//! - `show` (`SmoothDeckTaskbarShow`): spans the monitor (`WS_EX_TRANSPARENT | WS_EX_LAYERED`)
//!   so DirectComposition glass islands, elevation shadows, hover tooltips, and `Lens`
//!   magnification render unclipped while 100% of clicks pass through.
//! - `input` (`SmoothDeckTaskbarInput`): invisible non-activating window sized tightly to the
//!   bounding box of active glass pills and shaped with `SetWindowRgn`, so empty space around
//!   the floating islands remains click-through and fullscreen detectors never mistake the
//!   taskbar for a fullscreen app.

use crate::win_util::{hwnd, hwnd_id, MonitorInfo};
use crate::window::{push_event, MouseBtn, WinEvent, WM_APPBAR};
use smooth_shapes::Rect;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_USE_HOSTBACKDROPBRUSH,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn,
    RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SendInput, SetCapture, SetFocus, TrackMouseEvent, INPUT, INPUT_MOUSE,
    TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{ABN_FULLSCREENAPP, ABN_POSCHANGED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, RegisterClassExW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetPropW, SetWindowPos, ShowWindow,
    SwitchToThisWindow, CS_DBLCLKS, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSCOMMAND,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

pub const TASKBAR_SHOW_CLASS: PCWSTR = w!("SmoothDeckTaskbarShow");
pub const TASKBAR_INPUT_CLASS: PCWSTR = w!("SmoothDeckTaskbarInput");

const WM_MOUSELEAVE_CODE: u32 = 0x02A3;

thread_local! {
    static INPUT_ORIGINS: RefCell<HashMap<isize, (i32, i32)>> = RefCell::new(HashMap::new());
    static TRACKING_LEAVE: Cell<bool> = const { Cell::new(false) };
    static RELEASING_CAPTURE: Cell<bool> = const { Cell::new(false) };
}

/// Registers the two Win32 window classes used by `TaskbarWindowPair`.
pub fn register_taskbar_classes() -> windows::core::Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let arrow = LoadCursorW(None, IDC_ARROW)?;

        let show_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(taskbar_show_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: TASKBAR_SHOW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&show_wc);

        let input_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(taskbar_input_wnd_proc),
            hInstance: hinst.into(),
            hCursor: arrow,
            lpszClassName: TASKBAR_INPUT_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&input_wc);
        Ok(())
    }
}

/// Computes the tight monitor-local physical bounding box `(x, y, w, h)` covering all active
/// hit boxes `(left, top, right, bottom, radius_px)`, clamped to `[0..mon_w, 0..mon_h]`.
pub fn compute_input_bounds(
    boxes: &[(i32, i32, i32, i32, i32)],
    mon_w: i32,
    mon_h: i32,
) -> (i32, i32, i32, i32) {
    if boxes.is_empty() || mon_w <= 0 || mon_h <= 0 {
        return (0, 0, 1, 1);
    }
    let mut min_l = i32::MAX;
    let mut min_t = i32::MAX;
    let mut max_r = i32::MIN;
    let mut max_b = i32::MIN;
    for &(l, t, r, b, _) in boxes {
        let cl = l.clamp(0, mon_w);
        let ct = t.clamp(0, mon_h);
        let cr = r.clamp(0, mon_w);
        let cb = b.clamp(0, mon_h);
        if cr > cl && cb > ct {
            min_l = min_l.min(cl);
            min_t = min_t.min(ct);
            max_r = max_r.max(cr);
            max_b = max_b.max(cb);
        }
    }
    if min_l >= max_r || min_t >= max_b {
        return (0, 0, 1, 1);
    }
    (min_l, min_t, (max_r - min_l).max(1), (max_b - min_t).max(1))
}

/// Paired click-through rendering window (`show`) and region-shaped hit window (`input`).
pub struct TaskbarWindowPair {
    show: isize,
    input: isize,
    origin: (i32, i32),
    effective_size: (i32, i32),
    input_bounds: (i32, i32, i32, i32),
    last_regions: Vec<(i32, i32, i32, i32, i32)>,
    visible: bool,
}

impl TaskbarWindowPair {
    /// Creates the taskbar window pair on monitor `m`.
    /// `y_offset_px` trims height from the bottom edge (e.g. `0` in normal mode, or the native
    /// Windows taskbar height in `--try` trial mode so both bars sit cleanly stacked).
    pub fn new(m: &MonitorInfo, y_offset_px: i32) -> windows::core::Result<Self> {
        let eff_w = m.w;
        let eff_h = m.taskbar_height(y_offset_px);
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let common =
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;

            let show_h = CreateWindowExW(
                common | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                TASKBAR_SHOW_CLASS,
                w!("SmoothDeck Taskbar"),
                WS_POPUP,
                m.x,
                m.y,
                eff_w,
                eff_h,
                None,
                None,
                Some(hinst.into()),
                None,
            )?;
            let _ = SetLayeredWindowAttributes(show_h, COLORREF(0), 255, LWA_ALPHA);

            let input_h = match CreateWindowExW(
                common,
                TASKBAR_INPUT_CLASS,
                w!("SmoothDeck Taskbar Input"),
                WS_POPUP,
                m.x,
                m.y,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = DestroyWindow(show_h);
                    return Err(e);
                }
            };

            let empty_rgn = CreateRectRgn(0, 0, 0, 0);
            if SetWindowRgn(input_h, Some(empty_rgn), false) == 0 {
                let _ = DeleteObject(empty_rgn.into());
            }

            let one: i32 = 1;
            for h in [show_h, input_h] {
                let _ = SetPropW(
                    h,
                    w!("NonRudeHWND"),
                    Some(HANDLE(std::ptr::dangling_mut::<c_void>())),
                );
                let _ = DwmSetWindowAttribute(
                    h,
                    DWMWA_USE_HOSTBACKDROPBRUSH,
                    &one as *const i32 as *const _,
                    std::mem::size_of::<i32>() as u32,
                );
                let _ = DwmSetWindowAttribute(
                    h,
                    DWMWA_EXCLUDED_FROM_PEEK,
                    &one as *const i32 as *const _,
                    std::mem::size_of::<i32>() as u32,
                );
            }

            let show = hwnd_id(show_h);
            let input = hwnd_id(input_h);
            INPUT_ORIGINS.with_borrow_mut(|map| {
                map.insert(input, (m.x, m.y));
            });

            Ok(Self {
                show,
                input,
                origin: (m.x, m.y),
                effective_size: (eff_w, eff_h),
                input_bounds: (0, 0, 1, 1),
                last_regions: Vec::new(),
                visible: false,
            })
        }
    }

    pub fn show_hwnd(&self) -> isize {
        self.show
    }

    /// Repositions the taskbar windows after a DPI or display change.
    pub fn reposition(&mut self, m: &MonitorInfo, y_offset_px: i32) {
        let eff_w = m.w;
        let eff_h = m.taskbar_height(y_offset_px);
        self.origin = (m.x, m.y);
        self.effective_size = (eff_w, eff_h);
        INPUT_ORIGINS.with_borrow_mut(|map| {
            map.insert(self.input, self.origin);
        });
        unsafe {
            let _ = SetWindowPos(
                hwnd(self.show),
                Some(HWND_TOPMOST),
                m.x,
                m.y,
                eff_w,
                eff_h,
                SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOOWNERZORDER,
            );
        }
        // Discard old-DPI hit regions immediately. sync_taskbar supplies new
        // regions after layout. Even an empty region needs the new origin.
        self.last_regions.clear();
        self.input_bounds = (0, 0, 0, 0);
        self.apply_input_region(&[]);
    }

    /// Convenience wrapper accepting `TaskbarUi::sync`'s `(Rect, radius_dip)` DIP list directly.
    pub fn set_hit_regions_dip(&mut self, regions_dip: &[(Rect, f32)], scale: f32) {
        let mut px = Vec::with_capacity(regions_dip.len());
        for &(r, rad_dip) in regions_dip {
            let l = (r.x * scale).round() as i32;
            let t = (r.y * scale).round() as i32;
            let right = (r.right() * scale).round() as i32;
            let bottom = (r.bottom() * scale).round() as i32;
            let rad = (rad_dip * scale).round().max(0.0) as i32;
            if right > l && bottom > t {
                px.push((l, t, right, bottom, rad));
            }
        }
        self.set_hit_regions(&px);
    }

    /// Updates the clickable rounded rectangles (`(left, top, right, bottom, radius_px)` in
    /// monitor-local physical pixels). No-ops when the region list is unchanged.
    pub fn set_hit_regions(&mut self, regions_px: &[(i32, i32, i32, i32, i32)]) {
        if self.last_regions == regions_px {
            return;
        }
        self.last_regions.clear();
        self.last_regions.extend_from_slice(regions_px);

        if !self.visible {
            return;
        }
        self.apply_input_region(regions_px);
    }

    fn apply_input_region(&mut self, regions_px: &[(i32, i32, i32, i32, i32)]) {
        let bounds = compute_input_bounds(regions_px, self.effective_size.0, self.effective_size.1);
        unsafe {
            if bounds != self.input_bounds {
                let _ = SetWindowPos(
                    hwnd(self.input),
                    None,
                    self.origin.0 + bounds.0,
                    self.origin.1 + bounds.1,
                    bounds.2,
                    bounds.3,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOOWNERZORDER,
                );
                self.input_bounds = bounds;
            }

            let combined = CreateRectRgn(0, 0, 0, 0);
            for &(l, t, r, b, rad) in regions_px {
                let x1 = l - bounds.0;
                let y1 = t - bounds.1;
                let x2 = r - bounds.0 + 1;
                let y2 = b - bounds.1 + 1;
                let part = if rad > 0 {
                    CreateRoundRectRgn(x1, y1, x2, y2, rad * 2, rad * 2)
                } else {
                    CreateRectRgn(x1, y1, x2, y2)
                };
                CombineRgn(Some(combined), Some(combined), Some(part), RGN_OR);
                let _ = DeleteObject(part.into());
            }
            // OS takes ownership of `combined` on success; free it if SetWindowRgn fails.
            if SetWindowRgn(hwnd(self.input), Some(combined), false) == 0 {
                let _ = DeleteObject(combined.into());
            }
        }
    }

    /// Shows or hides both taskbar windows without taking foreground focus.
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        unsafe {
            let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
            let _ = ShowWindow(hwnd(self.show), cmd);
            let _ = ShowWindow(hwnd(self.input), cmd);
        }
        if visible {
            let regions = self.last_regions.clone();
            self.apply_input_region(&regions);
            self.raise_topmost();
        } else {
            self.apply_input_region(&[]);
        }
    }

    /// Ensures the taskbar pair stays at the top of the topmost Z-order band (`input` above `show`).
    pub fn raise_topmost(&self) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        unsafe {
            let _ = SetWindowPos(hwnd(self.show), Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd(self.input), Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
    }

    /// Temporarily activates the `input` window while a taskbar context menu or overflow popover
    /// is open so clicking anywhere outside fires `WM_ACTIVATE(WA_INACTIVE)` and `Esc` dismisses it.
    pub fn activate_for_popup(&self) {
        let h = hwnd(self.input);
        unsafe {
            let noop = [INPUT {
                r#type: INPUT_MOUSE,
                ..Default::default()
            }];
            if SendInput(&noop, std::mem::size_of::<INPUT>() as i32) == 1 {
                let _ = SetForegroundWindow(h);
            } else {
                SwitchToThisWindow(h, true);
            }
            let _ = SetFocus(Some(h));
        }
    }
}

impl Drop for TaskbarWindowPair {
    fn drop(&mut self) {
        INPUT_ORIGINS.with_borrow_mut(|map| {
            map.remove(&self.input);
        });
        unsafe {
            let _ = DestroyWindow(hwnd(self.input));
            let _ = DestroyWindow(hwnd(self.show));
        }
    }
}

fn client_to_monitor_local(h: HWND, l: LPARAM) -> (i32, i32) {
    let cx = (l.0 & 0xffff) as i16 as i32;
    let cy = ((l.0 >> 16) & 0xffff) as i16 as i32;
    let mut pt = POINT { x: cx, y: cy };
    unsafe {
        let _ = ClientToScreen(h, &mut pt);
    }
    let origin = INPUT_ORIGINS
        .with_borrow(|map| map.get(&hwnd_id(h)).copied())
        .unwrap_or((0, 0));
    (pt.x - origin.0, pt.y - origin.1)
}

unsafe extern "system" fn taskbar_show_wnd_proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    match msg {
        WM_APPBAR => {
            match w.0 as u32 {
                ABN_POSCHANGED => push_event(WinEvent::AppBarPosChanged),
                ABN_FULLSCREENAPP => push_event(WinEvent::AppBarFullscreen(l.0 != 0)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SYSCOMMAND | WM_CLOSE => LRESULT(0),
        _ => DefWindowProcW(h, msg, w, l),
    }
}

unsafe extern "system" fn taskbar_input_wnd_proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ACTIVATE => {
            if (w.0 & 0xffff) == WA_INACTIVE as usize {
                push_event(WinEvent::TaskbarDismissPopovers);
            }
            DefWindowProcW(h, msg, w, l)
        }
        WM_CANCELMODE => {
            push_event(WinEvent::TaskbarCaptureLost);
            DefWindowProcW(h, msg, w, l)
        }
        WM_KEYDOWN => {
            if w.0 == 0x1B {
                push_event(WinEvent::TaskbarCaptureLost);
                push_event(WinEvent::TaskbarDismissPopovers);
                return LRESULT(0);
            }
            DefWindowProcW(h, msg, w, l)
        }
        WM_MOUSEMOVE => {
            if !TRACKING_LEAVE.replace(true) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            let (x, y) = client_to_monitor_local(h, l);
            push_event(WinEvent::TaskbarMove(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE_CODE => {
            TRACKING_LEAVE.set(false);
            push_event(WinEvent::TaskbarLeave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = client_to_monitor_local(h, l);
            let _ = SetCapture(h);
            push_event(WinEvent::TaskbarPress(MouseBtn::Left, x, y));
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let (x, y) = client_to_monitor_local(h, l);
            push_event(WinEvent::TaskbarPress(MouseBtn::Right, x, y));
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            let (x, y) = client_to_monitor_local(h, l);
            push_event(WinEvent::TaskbarPress(MouseBtn::Middle, x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = client_to_monitor_local(h, l);
            RELEASING_CAPTURE.set(true);
            let _ = ReleaseCapture();
            RELEASING_CAPTURE.set(false);
            push_event(WinEvent::TaskbarRelease(MouseBtn::Left, x, y));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = client_to_monitor_local(h, l);
            push_event(WinEvent::TaskbarRelease(MouseBtn::Right, x, y));
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            let (x, y) = client_to_monitor_local(h, l);
            push_event(WinEvent::TaskbarRelease(MouseBtn::Middle, x, y));
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if !RELEASING_CAPTURE.get() {
                push_event(WinEvent::TaskbarCaptureLost);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as i16) as i32;
            push_event(WinEvent::TaskbarWheel(delta));
            LRESULT(0)
        }
        WM_SYSCOMMAND | WM_CLOSE => LRESULT(0),
        _ => DefWindowProcW(h, msg, w, l),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_monitor_hit_regions_stay_inside_physical_extent() {
        let stale = [(2000, 1100, 2300, 1200, 12)];
        assert_eq!(compute_input_bounds(&stale, 1280, 720), (0, 0, 1, 1));
        let fresh = [(-50, 600, 240, 721, 12), (900, 650, 1500, 800, 12)];
        assert_eq!(compute_input_bounds(&fresh, 1280, 720), (0, 600, 1280, 120));
        assert_eq!(compute_input_bounds(&[], 1280, 720), (0, 0, 1, 1));
    }
}
