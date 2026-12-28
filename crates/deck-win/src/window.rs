use crate::hotkey::HOTKEY_ID;
use crate::tray::WM_TRAY;
use crate::win_util::{hwnd, hwnd_id, take_pwstr, MonitorInfo};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HANDLE, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_USE_HOSTBACKDROPBRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const HOST_CLASS: windows::core::PCWSTR = w!("SmoothDeckHost");
pub const OVERLAY_CLASS: windows::core::PCWSTR = w!("SmoothDeckOverlay");

pub const TIMER_FRAME: usize = 1;
pub const TIMER_HIDE: usize = 2;
pub const TIMER_LONG_PRESS: usize = 3;
pub const TIMER_EDGE_FLIP: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug)]
pub enum WinEvent {
    Hotkey,
    ToggleRequest,
    TrayLeftClick,
    TrayRightClick,
    MenuCommand(usize),
    IconsReady,
    Move(i32, i32),
    Leave,
    Press(MouseBtn, i32, i32),
    Release(MouseBtn, i32, i32),
    Wheel(i32, bool), // (delta, horizontal)
    KeyDown(u16),
    Char(char),
    DropFiles(Vec<PathBuf>),
    Timer(usize),
    DpiChanged,
    DisplayChanged,
    Quit,
}

thread_local! {
    static QUEUE: RefCell<VecDeque<WinEvent>> = const { RefCell::new(VecDeque::new()) };
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static TOGGLE_MSG: Cell<u32> = const { Cell::new(0) };
}

pub fn toggle_message_id() -> u32 {
    TOGGLE_MSG.with(|m| {
        let mut id = m.get();
        if id == 0 {
            id = unsafe { RegisterWindowMessageW(w!("SmoothDeckToggleInstance")) };
            m.set(id);
        }
        id
    })
}

pub fn push_event(e: WinEvent) {
    QUEUE.with_borrow_mut(|q| {
        if let (WinEvent::Move(..), Some(WinEvent::Move(..))) = (&e, q.back()) {
            q.pop_back();
        }
        q.push_back(e);
    });
    if !WAKE_PENDING.replace(true) {
        unsafe {
            let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn next_event() -> Option<WinEvent> {
    let e = QUEUE.with_borrow_mut(|q| q.pop_front());
    if e.is_none() {
        WAKE_PENDING.set(false);
    }
    e
}

pub fn register_classes() -> windows::core::Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let arrow = LoadCursorW(None, IDC_ARROW)?;

        let host_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: HOST_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&host_wc);

        let overlay_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: arrow,
            lpszClassName: OVERLAY_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&overlay_wc);
        let _ = toggle_message_id();
        Ok(())
    }
}

pub fn create_host_window() -> windows::core::Result<isize> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let h = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            HOST_CLASS,
            w!("SmoothDeck Host"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )?;
        Ok(hwnd_id(h))
    }
}

pub fn create_overlay_window(m: &MonitorInfo) -> windows::core::Result<isize> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let h = CreateWindowExW(
            ex,
            OVERLAY_CLASS,
            &HSTRING::from("SmoothDeck"),
            WS_POPUP,
            m.x,
            m.y,
            m.w,
            m.h,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // Prevent Windows from treating the fullscreen overlay as a game/DND trigger.
        let _ = SetPropW(h, w!("NonRudeHWND"), Some(HANDLE(std::ptr::dangling_mut::<std::ffi::c_void>())));
        let one: i32 = 1;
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
        DragAcceptFiles(h, true);
        Ok(hwnd_id(h))
    }
}

pub fn move_overlay(overlay: isize, m: &MonitorInfo) {
    unsafe {
        let _ = SetWindowPos(
            hwnd(overlay),
            Some(HWND_TOPMOST),
            m.x,
            m.y,
            m.w,
            m.h,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

pub fn show_overlay(overlay: isize, show: bool) {
    unsafe {
        if show {
            let _ = ShowWindow(hwnd(overlay), SW_SHOW);
            let _ = SetWindowPos(
                hwnd(overlay),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd(overlay));
            let _ = SetFocus(Some(hwnd(overlay)));
        } else {
            let _ = ShowWindow(hwnd(overlay), SW_HIDE);
        }
    }
}

pub fn set_timer(owner: isize, id: usize, ms: u32) {
    unsafe {
        let _ = SetTimer(Some(hwnd(owner)), id, ms, None);
    }
}

pub fn kill_timer(owner: isize, id: usize) {
    unsafe {
        let _ = KillTimer(Some(hwnd(owner)), id);
    }
}

pub fn notify_existing_instance() -> bool {
    unsafe {
        if let Ok(h) = FindWindowW(HOST_CLASS, w!("SmoothDeck Host")) {
            let _ = PostMessageW(Some(h), toggle_message_id(), WPARAM(0), LPARAM(0));
            return true;
        }
        false
    }
}

unsafe extern "system" fn wnd_proc(
    h: windows::Win32::Foundation::HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    let toggle_msg = TOGGLE_MSG.with(|m| m.get());
    if toggle_msg != 0 && msg == toggle_msg {
        push_event(WinEvent::ToggleRequest);
        return LRESULT(0);
    }

    match msg {
        WM_HOTKEY => {
            if w.0 as i32 == HOTKEY_ID {
                push_event(WinEvent::Hotkey);
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (l.0 & 0xffff) as u32;
            match event {
                WM_LBUTTONUP => push_event(WinEvent::TrayLeftClick),
                WM_RBUTTONUP | WM_CONTEXTMENU => push_event(WinEvent::TrayRightClick),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = w.0 & 0xffff;
            if cmd != 0 {
                push_event(WinEvent::MenuCommand(cmd));
            }
            LRESULT(0)
        }
        crate::icons::WM_ICON_READY => {
            push_event(WinEvent::IconsReady);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Move(x, y));
            LRESULT(0)
        }
        // WM_MOUSELEAVE
        0x02A3 => {
            push_event(WinEvent::Leave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = unpack_xy(l);
            let _ = SetCapture(h);
            push_event(WinEvent::Press(MouseBtn::Left, x, y));
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Press(MouseBtn::Right, x, y));
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Press(MouseBtn::Middle, x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(l);
            let _ = ReleaseCapture();
            push_event(WinEvent::Release(MouseBtn::Left, x, y));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Release(MouseBtn::Right, x, y));
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Release(MouseBtn::Middle, x, y));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as i16) as i32;
            push_event(WinEvent::Wheel(delta, false));
            LRESULT(0)
        }
        WM_MOUSEHWHEEL => {
            let delta = ((w.0 >> 16) as i16) as i32;
            push_event(WinEvent::Wheel(delta, true));
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            push_event(WinEvent::KeyDown(w.0 as u16));
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(w.0 as u32) {
                push_event(WinEvent::Char(ch));
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(w.0 as *mut _);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
                }
            }
            DragFinish(hdrop);
            if !paths.is_empty() {
                push_event(WinEvent::DropFiles(paths));
            }
            LRESULT(0)
        }
        WM_TIMER => {
            push_event(WinEvent::Timer(w.0));
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = l.0 as *const windows::Win32::Foundation::RECT;
            if !suggested.is_null() {
                let r = *suggested;
                let _ = SetWindowPos(
                    h,
                    Some(HWND_TOPMOST),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            push_event(WinEvent::DpiChanged);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            push_event(WinEvent::DisplayChanged);
            LRESULT(0)
        }
        WM_CLOSE => {
            // Do not destroy on Alt+F4; instead hide via Esc-like flow or ignore.
            push_event(WinEvent::KeyDown(0x1B));
            LRESULT(0)
        }
        WM_DESTROY => {
            if h == FindWindowW(HOST_CLASS, w!("SmoothDeck Host")).unwrap_or_default() {
                push_event(WinEvent::Quit);
            }
            DefWindowProcW(h, msg, w, l)
        }
        _ => {
            let _unused: fn(windows::core::PWSTR) -> String = take_pwstr;
            DefWindowProcW(h, msg, w, l)
        }
    }
}

fn unpack_xy(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32)
}
