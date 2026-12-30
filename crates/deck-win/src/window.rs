//! Win32 window registration, Desktop Z-order management, system broadcast host,
//! and unified UI event queue for SmoothDeck.

use crate::hotkey::{ALTERNATE_ID, EXIT_HOTKEY_ID, HOTKEY_ID};
use crate::power::Connection;
use crate::shell_native::{self, DesktopAnchor};
use crate::taskbar_host::{self, TaskbarWindowPair};
use crate::tray::WM_TRAY;
use crate::win_tracker::WM_TRACKER_EVENT;
use crate::win_util::{hwnd, hwnd_id, MonitorInfo};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_EXCLUDED_FROM_PEEK, DWMWA_USE_HOSTBACKDROPBRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, ABN_FULLSCREENAPP, ABN_POSCHANGED, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DeregisterShellHookWindow, FindWindowW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    KillTimer, LoadCursorW, PostMessageW, PostThreadMessageW, RegisterClassExW,
    RegisterShellHookWindow, RegisterWindowMessageW, SetForegroundWindow, SetPropW, SetTimer,
    SetWindowPos, ShowWindow, CS_DBLCLKS, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, MSGFLT_ALLOW,
    SC_MINIMIZE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_SHOW, SW_SHOWNOACTIVATE, UNICODE_NOCHAR, WINDOWPOS, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_DROPFILES, WM_ENDSESSION, WM_HOTKEY, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER, WM_UNICHAR, WM_WINDOWPOSCHANGING, WM_WTSSESSION_CHANGE,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
    WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_SYSCOLORCHANGE, WM_THEMECHANGED};

pub const HOST_CLASS: PCWSTR = w!("SmoothDeckHost");
pub const DESKTOP_CLASS: PCWSTR = w!("SmoothDeckDesktop");

/// AppBar callback message registered with `SHAppBarMessage(ABM_NEW)`.
pub const WM_APPBAR: u32 = WM_APP + 30;

/// Shell hook notification codes not exported as named constants in `windows 0.62.2`.
pub const HSHELL_RUDEAPPACTIVATED: u32 = 0x8004;
pub const HSHELL_FLASH: u32 = 0x8006;

const WM_MOUSELEAVE_CODE: u32 = 0x02A3;
const WM_COPYGLOBALDATA_CODE: u32 = 0x0049;

pub const TIMER_FRAME: usize = 1;
pub const TIMER_LONG_PRESS: usize = 3;
pub const TIMER_EDGE_FLIP: usize = 4;
pub const TIMER_ZORDER_GUARD: usize = 5;
pub const TIMER_SHELL_CHECK: usize = 6;
pub const TIMER_TASKBAR_CLOCK: usize = 7;
pub const TIMER_TASKBAR_TOOLTIP: usize = 8;
pub const TIMER_REHIDE_FOLLOWUP: usize = 9;

/// Z-order presentation mode of SmoothDeck's Desktop surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopMode {
    /// Persistent Windows desktop anchored directly above Explorer's desktop host
    /// (`Progman` or raised `WorkerW`), strictly below all normal windows.
    Desktop,
    /// Temporarily promoted above normal windows (below the Glass Taskbar) when
    /// summoned via Hotkey or Spotlight.
    Overlay,
}

/// Cross-instance IPC command posted to `SmoothDeckHost`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum IpcCommand {
    Toggle = 1,
    Quit = 2,
}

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
    IpcQuit,
    TrayLeftClick,
    TrayRightClick,
    MenuCommand(usize),
    IconsReady,
    TrackerWake,
    ShellHook(u32, isize),
    ExplorerRestarted,
    AppBarPosChanged,
    AppBarFullscreen(bool),
    SettingChanged,
    SessionLocked(bool),
    PowerChanged,
    ConnectionChanged(Connection),
    Move(i32, i32),
    Leave,
    Press(MouseBtn, i32, i32),
    Release(MouseBtn, i32, i32),
    Wheel(i32, bool), // (delta, horizontal)
    KeyDown(u16),
    Deactivated,
    Char(char),
    DropFiles(Option<Vec<PathBuf>>),
    TaskbarMove(i32, i32),
    TaskbarLeave,
    TaskbarPress(MouseBtn, i32, i32),
    TaskbarRelease(MouseBtn, i32, i32),
    TaskbarWheel(i32),
    TaskbarDismissPopovers,
    TaskbarCaptureLost,
    DesktopCaptureLost,
    Timer(usize),
    DpiChanged,
    DisplayChanged,
    Quit,
}

/// A Unicode desktop window receives WM_CHAR one UTF-16 code unit at a
/// time. Never join a high surrogate to a different input session.
#[derive(Default)]
struct TextInput {
    high: Option<u16>,
    composing: bool,
}

impl TextInput {
    fn character(&mut self, unit: u16) -> Option<char> {
        let lead = self.high.take();
        match unit {
            0xd800..=0xdbff => {
                self.high = Some(unit);
                None
            }
            0xdc00..=0xdfff => char::decode_utf16([lead?, unit]).next()?.ok(),
            _ => char::from_u32(u32::from(unit)),
        }
    }
}

thread_local! {
    static TEXT_INPUT: RefCell<TextInput> = RefCell::default();
    static QUEUE: RefCell<VecDeque<WinEvent>> = const { RefCell::new(VecDeque::new()) };
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static IPC_MSG: Cell<u32> = const { Cell::new(0) };
    static SHELLHOOK_MSG: Cell<u32> = const { Cell::new(0) };
    static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    static LIVE_SHELL: Cell<bool> = const { Cell::new(false) };
    static HOST_HWND: Cell<isize> = const { Cell::new(0) };
    static DESKTOP_HWND: Cell<isize> = const { Cell::new(0) };
    static DESKTOP_MODE: Cell<DesktopMode> = const { Cell::new(DesktopMode::Desktop) };
    static IN_ZORDER_SYNC: Cell<bool> = const { Cell::new(false) };
    static RELEASING_DESKTOP_CAPTURE: Cell<bool> = const { Cell::new(false) };
    static DESKTOP_TRACKING_LEAVE: Cell<bool> = const { Cell::new(false) };
}

struct ZOrderSyncGuard;

impl ZOrderSyncGuard {
    fn enter() -> Self {
        IN_ZORDER_SYNC.set(true);
        Self
    }
}

impl Drop for ZOrderSyncGuard {
    fn drop(&mut self) {
        IN_ZORDER_SYNC.set(false);
    }
}

pub fn ipc_message_id() -> u32 {
    IPC_MSG.with(|m| {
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
        match (&e, q.back()) {
            (WinEvent::Move(..), Some(WinEvent::Move(..)))
            | (WinEvent::TaskbarMove(..), Some(WinEvent::TaskbarMove(..))) => {
                q.pop_back();
            }
            _ => {}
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

        let desktop_wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: arrow,
            lpszClassName: DESKTOP_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&desktop_wc);

        let _ = ipc_message_id();
        SHELLHOOK_MSG.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        TASKBAR_CREATED_MSG.set(RegisterWindowMessageW(w!("TaskbarCreated")));
    }

    taskbar_host::register_taskbar_classes()?;
    Ok(())
}

/// Creates the invisible top-level system-event host window.
/// Uses `WS_POPUP` (never shown) rather than `HWND_MESSAGE` so top-level broadcasts
/// (`TaskbarCreated`, `SHELLHOOK`, `WM_SETTINGCHANGE`, `WM_DISPLAYCHANGE`, `WM_ENDSESSION`)
/// are reliably delivered.
pub fn create_host_window(trial: bool) -> windows::core::Result<isize> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            HOST_CLASS,
            &crate::guard::host_title(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let _ = RegisterShellHookWindow(h);
        let _ = WTSRegisterSessionNotification(h, NOTIFY_FOR_THIS_SESSION);
        let _ = ChangeWindowMessageFilterEx(h, ipc_message_id(), MSGFLT_ALLOW, None);
        let id = hwnd_id(h);
        LIVE_SHELL.set(!trial);
        HOST_HWND.set(id);
        Ok(id)
    }
}

/// Creates SmoothDeck's persistent Desktop surface window (no `WS_EX_TOPMOST`, no `WS_EX_NOACTIVATE`
/// so Search/rename receives keyboard focus while `WM_WINDOWPOSCHANGING` pins Z-order below apps).
pub fn create_desktop_window(m: &MonitorInfo) -> windows::core::Result<isize> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW;
        let h = CreateWindowExW(
            ex,
            DESKTOP_CLASS,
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
        let _ = SetPropW(
            h,
            w!("NonRudeHWND"),
            Some(HANDLE(std::ptr::dangling_mut::<c_void>())),
        );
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
        let _ = ChangeWindowMessageFilterEx(h, WM_DROPFILES, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYGLOBALDATA_CODE, MSGFLT_ALLOW, None);

        let id = hwnd_id(h);
        DESKTOP_HWND.set(id);
        DESKTOP_MODE.set(DesktopMode::Desktop);
        Ok(id)
    }
}

/// Shows the Desktop window initially without stealing focus and anchors it directly above
/// Explorer's desktop host (`Progman` / `WorkerW`).
pub fn show_desktop_initial(desktop: isize) {
    DESKTOP_MODE.set(DesktopMode::Desktop);
    unsafe {
        let _guard = ZOrderSyncGuard::enter();
        let _ = ShowWindow(hwnd(desktop), SW_SHOWNOACTIVATE);
    }
    sync_desktop_zorder(desktop);
}

/// Transitions SmoothDeck's Desktop window between persistent `Desktop` layer and
/// temporary `Overlay` (Hotkey / Spotlight) layer, always keeping `taskbar_pair` above both.
pub fn set_desktop_mode(
    desktop: isize,
    mode: DesktopMode,
    taskbar_pair: Option<&TaskbarWindowPair>,
) {
    DESKTOP_MODE.set(mode);
    let h = hwnd(desktop);
    match mode {
        DesktopMode::Overlay => {
            unsafe {
                let _guard = ZOrderSyncGuard::enter();
                let _ = ShowWindow(h, SW_SHOW);
                let _ = SetWindowPos(
                    h,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                let _ = SetForegroundWindow(h);
                let _ = SetFocus(Some(h));
            }
            if let Some(pair) = taskbar_pair {
                pair.raise_topmost();
            }
        }
        DesktopMode::Desktop => {
            unsafe {
                let _guard = ZOrderSyncGuard::enter();
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    h,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            sync_desktop_zorder(desktop);
            if let Some(pair) = taskbar_pair {
                pair.raise_topmost();
            }
        }
    }
}

/// Re-anchors the Desktop window immediately above Explorer's desktop host (`Progman` or
/// raised `WorkerW`). No-op while in `DesktopMode::Overlay`.
pub fn sync_desktop_zorder(desktop: isize) {
    if DESKTOP_MODE.get() != DesktopMode::Desktop || desktop == 0 {
        return;
    }
    let h = hwnd(desktop);
    let _guard = ZOrderSyncGuard::enter();
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        if let DesktopAnchor::InsertAfter(after) = shell_native::desktop_insert_after(h) {
            let _ = SetWindowPos(
                h,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// Reject virtual sources, truncated IDs and cloned displays. A display number
/// or HMONITOR can be reused immediately after docking and is not a profile key.
fn monitor_key(interfaces: &[String]) -> Option<String> {
    let [path] = interfaces else { return None };
    let lower = path.to_ascii_lowercase();
    let id = lower.strip_prefix(r"\\?\display#")?;
    let mut parts = id.split('#');
    let model = parts.next()?;
    let instance = parts.next()?;
    let class = parts.next()?;
    if model.is_empty()
        || instance.is_empty()
        || parts.next().is_some()
        || class != "{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        || id.chars().any(char::is_control)
    {
        return None;
    }
    Some(deck_core::make_id("display", &lower))
}

pub fn display_key(monitor: &MonitorInfo) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, GetMonitorInfoW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ACTIVE, HMONITOR,
        MONITORINFOEXW,
    };
    use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        if !GetMonitorInfoW(HMONITOR(monitor.id as *mut _), &mut info.monitorInfo).as_bool()
            || info.szDevice[0] == 0
            || !info.szDevice.contains(&0)
        {
            return None;
        }
        let mut names = Vec::new();
        for number in 0..64 {
            let mut device = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                number,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
            .as_bool()
            {
                return monitor_key(&names);
            }
            if device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) {
                let end = device.DeviceID.iter().position(|c| *c == 0)?;
                names.push(String::from_utf16(&device.DeviceID[..end]).ok()?);
            }
        }
    }
    None
}

pub fn desktop_covers(desktop: isize, m: &MonitorInfo) -> bool {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(hwnd(desktop), &mut r).is_ok() })
        && (r.left, r.top, r.right, r.bottom) == (m.x, m.y, m.x + m.w, m.y + m.h)
}

/// Moves and resizes the Desktop window to monitor `m` while preserving its current Z-order mode.
pub fn move_desktop(desktop: isize, m: &MonitorInfo) {
    let h = hwnd(desktop);
    unsafe {
        let _guard = ZOrderSyncGuard::enter();
        let _ = SetWindowPos(
            h,
            None,
            m.x,
            m.y,
            m.w,
            m.h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
    if DESKTOP_MODE.get() == DesktopMode::Desktop {
        sync_desktop_zorder(desktop);
    }
}

/// Sends an IPC command (`Toggle` or `Quit`) to an already-running instance and returns its PID.
pub fn send_ipc_command(cmd: IpcCommand) -> Option<u32> {
    unsafe {
        let h = FindWindowW(HOST_CLASS, &crate::guard::host_title()).ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == 0 || ipc_message_id() == 0 {
            return None;
        }
        if matches!(cmd, IpcCommand::Toggle) {
            let _ = AllowSetForegroundWindow(pid);
        }
        PostMessageW(Some(h), ipc_message_id(), WPARAM(cmd as usize), LPARAM(0))
            .ok()
            .map(|()| pid)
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

pub fn release_desktop_capture() {
    unsafe {
        let desktop = DESKTOP_HWND.get();
        if desktop != 0 && hwnd_id(GetCapture()) == desktop {
            // ReleaseCapture sends WM_CAPTURECHANGED synchronously.
            RELEASING_DESKTOP_CAPTURE.set(true);
            let _ = ReleaseCapture();
            RELEASING_DESKTOP_CAPTURE.set(false);
        }
    }
}

fn read_drop(
    count: u32,
    mut query: impl FnMut(u32, Option<&mut [u16]>) -> u32,
) -> Option<Vec<PathBuf>> {
    if count > 512 {
        return None;
    }
    let mut remaining = 1_048_576usize;
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        let len = query(i, None) as usize;
        if !(1..=32767).contains(&len) {
            return None;
        }
        remaining = remaining.checked_sub(len)?;
        let mut buf = vec![0u16; len + 1];
        if query(i, Some(&mut buf)) as usize != len || buf[len] != 0 || buf[..len].contains(&0) {
            return None;
        }
        paths.push(PathBuf::from(String::from_utf16(&buf[..len]).ok()?));
    }
    Some(paths)
}

unsafe extern "system" fn wnd_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let is_host = hwnd_id(h) == HOST_HWND.get();
    let is_desktop = hwnd_id(h) == DESKTOP_HWND.get();

    let ipc_msg = IPC_MSG.get();
    if is_host && ipc_msg != 0 && msg == ipc_msg {
        if w.0 == IpcCommand::Quit as usize {
            push_event(WinEvent::IpcQuit);
        } else {
            push_event(WinEvent::ToggleRequest);
        }
        return LRESULT(0);
    }

    let shellhook_msg = SHELLHOOK_MSG.get();
    if shellhook_msg != 0 && msg == shellhook_msg {
        if is_host {
            push_event(WinEvent::ShellHook(w.0 as u32, l.0));
        }
        return LRESULT(0);
    }

    let taskbar_created_msg = TASKBAR_CREATED_MSG.get();
    if taskbar_created_msg != 0 && msg == taskbar_created_msg {
        if is_host {
            push_event(WinEvent::ExplorerRestarted);
        }
        return LRESULT(0);
    }

    match msg {
        WM_WINDOWPOSCHANGING if is_desktop => {
            if DESKTOP_MODE.get() == DesktopMode::Desktop && !IN_ZORDER_SYNC.get() {
                let wp = l.0 as *mut WINDOWPOS;
                if !wp.is_null() {
                    let wp = &mut *wp;
                    if !wp.flags.contains(SWP_NOZORDER) {
                        match shell_native::desktop_insert_after(h) {
                            DesktopAnchor::AlreadyCorrect => {
                                wp.flags |= SWP_NOZORDER;
                            }
                            DesktopAnchor::InsertAfter(after) => {
                                wp.hwndInsertAfter = after;
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
            DefWindowProcW(h, msg, w, l)
        }
        WM_SYSCOMMAND if is_desktop => {
            if DESKTOP_MODE.get() == DesktopMode::Desktop && (w.0 & 0xFFF0) == SC_MINIMIZE as usize
            {
                return LRESULT(0);
            }
            DefWindowProcW(h, msg, w, l)
        }
        WM_HOTKEY if is_host => {
            match w.0 as i32 {
                HOTKEY_ID | ALTERNATE_ID => push_event(WinEvent::Hotkey),
                EXIT_HOTKEY_ID if LIVE_SHELL.get() => push_event(WinEvent::Quit),
                _ => {}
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
        WM_TRACKER_EVENT => {
            push_event(WinEvent::TrackerWake);
            LRESULT(0)
        }
        WM_APPBAR => {
            match w.0 as u32 {
                ABN_POSCHANGED => push_event(WinEvent::AppBarPosChanged),
                ABN_FULLSCREENAPP => push_event(WinEvent::AppBarFullscreen(l.0 != 0)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            if is_host {
                push_event(WinEvent::SettingChanged);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST if is_host => {
            push_event(WinEvent::PowerChanged);
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            if is_host {
                match w.0 as u32 {
                    WTS_SESSION_LOCK => push_event(WinEvent::SessionLocked(true)),
                    WTS_SESSION_UNLOCK => push_event(WinEvent::SessionLocked(false)),
                    WTS_CONSOLE_CONNECT => {
                        push_event(WinEvent::ConnectionChanged(Connection::Local))
                    }
                    WTS_REMOTE_CONNECT => {
                        push_event(WinEvent::ConnectionChanged(Connection::Remote))
                    }
                    WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => {
                        push_event(WinEvent::ConnectionChanged(Connection::Disconnected));
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if is_host && w.0 != 0 {
                if LIVE_SHELL.get() {
                    shell_native::restore_all_async(Duration::from_secs(2));
                }
                push_event(WinEvent::Quit);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if is_desktop && !DESKTOP_TRACKING_LEAVE.replace(true) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            let (x, y) = unpack_xy(l);
            push_event(WinEvent::Move(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE_CODE => {
            if is_desktop {
                DESKTOP_TRACKING_LEAVE.set(false);
            }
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
        WM_CAPTURECHANGED if is_desktop => {
            if !RELEASING_DESKTOP_CAPTURE.get() {
                push_event(WinEvent::DesktopCaptureLost);
            }
            LRESULT(0)
        }
        WM_CANCELMODE if is_desktop => {
            push_event(WinEvent::DesktopCaptureLost);
            release_desktop_capture();
            DefWindowProcW(h, msg, w, l)
        }
        WM_LBUTTONUP => {
            let (x, y) = unpack_xy(l);
            release_desktop_capture();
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
        windows::Win32::UI::WindowsAndMessaging::WM_ACTIVATEAPP if is_desktop && w.0 == 0 => {
            push_event(WinEvent::Deactivated);
            DefWindowProcW(h, msg, w, l)
        }
        WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION | WM_KILLFOCUS if is_desktop => {
            TEXT_INPUT.replace(TextInput {
                high: None,
                composing: msg == WM_IME_STARTCOMPOSITION,
            });
            DefWindowProcW(h, msg, w, l)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if is_desktop => {
            // Arrow keys, Backspace, Escape and Return belong to the IME
            // while its candidate list is active.
            if TEXT_INPUT.with_borrow(|input| input.composing) {
                return DefWindowProcW(h, msg, w, l);
            }
            // A held Return must not open a card search and launch its first
            // result. Space still delivers WM_CHAR while editing ordinary text.
            if (matches!(w.0, 0x72 | 0x75) && msg == WM_SYSKEYDOWN)
                || (matches!(w.0, 0x72 | 0x75 | 0x0d | 0x20) && l.0 & (1 << 30) != 0)
            {
                return DefWindowProcW(h, msg, w, l);
            }
            push_event(WinEvent::KeyDown(w.0 as u16));
            LRESULT(0)
        }
        WM_CHAR if is_desktop => {
            if let Some(ch) = TEXT_INPUT.with_borrow_mut(|input| input.character(w.0 as u16)) {
                push_event(WinEvent::Char(ch));
            }
            LRESULT(0)
        }
        WM_UNICHAR if is_desktop => {
            if w.0 == UNICODE_NOCHAR as usize {
                return LRESULT(1);
            }
            TEXT_INPUT.with_borrow_mut(|input| input.high = None);
            if let Some(ch) = u32::try_from(w.0).ok().and_then(char::from_u32) {
                push_event(WinEvent::Char(ch));
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(w.0 as *mut _);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let paths = read_drop(count, |i, buffer| DragQueryFileW(hdrop, i, buffer));
            DragFinish(hdrop);
            if count > 0 && is_desktop {
                push_event(WinEvent::DropFiles(paths));
            }
            LRESULT(0)
        }
        WM_TIMER => {
            push_event(WinEvent::Timer(w.0));
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // Suggested rectangles preserve the size of a normal window.
            // This borderless desktop must exactly fill the active monitor.
            if is_desktop {
                push_event(WinEvent::DpiChanged);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if is_host {
                push_event(WinEvent::DisplayChanged);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Do not destroy Desktop on Alt+F4; route to Escape/dismiss flow.
            if is_desktop {
                push_event(WinEvent::KeyDown(0x1B));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if hwnd_id(h) == HOST_HWND.get() {
                let _ = DeregisterShellHookWindow(h);
                let _ = WTSUnRegisterSessionNotification(h);
                push_event(WinEvent::Quit);
            }
            DefWindowProcW(h, msg, w, l)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn unpack_xy(l: LPARAM) -> (i32, i32) {
    (
        (l.0 & 0xffff) as i16 as i32,
        ((l.0 >> 16) & 0xffff) as i16 as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_identity_uses_the_interface_not_a_display_number() {
        let a =
            r"\\?\DISPLAY#DEL1000#5&af&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".to_string();
        let b = a.replace("UID1", "UID2");
        let key = monitor_key(std::slice::from_ref(&a)).unwrap();
        assert!(key.starts_with("display-") && !key.contains("DEL"));
        assert_eq!(Some(key.clone()), monitor_key(&[a.to_ascii_lowercase()]));
        assert_ne!(Some(key), monitor_key(std::slice::from_ref(&b)));
        assert!(monitor_key(&[a.clone(), b]).is_none());
        assert!(monitor_key(&[]).is_none());
        assert!(monitor_key(&[a[..30].into()]).is_none());
        assert!(monitor_key(&[r"\\.\DISPLAY1".into()]).is_none());
    }

    #[test]
    fn file_drop_rejects_invalid_sizes_and_partial_utf16_reads_atomically() {
        assert!(read_drop(513, |_, _| panic!("unexpected query")).is_none());
        assert!(read_drop(2, |_, _| u32::MAX).is_none());
        assert!(read_drop(2, |i, buffer| {
            if let Some(out) = buffer {
                out[0] = if i == 1 { 0xd800 } else { 65 };
            }
            1
        })
        .is_none());
        assert!(read_drop(1, |_, b| if b.is_some() { 1 } else { 2 }).is_none());
        assert!(read_drop(65, |_, b| {
            if let Some(out) = b {
                out[..32767].fill(65);
            }
            32767
        })
        .is_none());
        let paths = read_drop(2, |i, b| {
            if let Some(out) = b {
                out[0] = 65 + i as u16;
            }
            1
        })
        .unwrap();
        assert_eq!(paths, vec![PathBuf::from("A"), PathBuf::from("B")]);
    }

    #[test]
    fn supplementary_characters_reach_search_and_renaming_once() {
        DESKTOP_HWND.set(42);
        let text = "中𠮷文🧭";
        for code in text.encode_utf16() {
            unsafe {
                wnd_proc(hwnd(42), WM_CHAR, WPARAM(code as usize), LPARAM(0));
            }
        }
        let mut received = String::new();
        while let Some(event) = next_event() {
            if let WinEvent::Char(ch) = event {
                received.push(ch);
            }
        }
        DESKTOP_HWND.set(0);
        assert_eq!(received, text);
    }

    #[test]
    fn invalid_utf16_never_poison_the_next_character_or_focus_session() {
        let mut input = TextInput::default();
        assert_eq!(input.character(0xdc00), None);
        assert_eq!(input.character(0xd800), None);
        assert_eq!(input.character(b'a' as u16), Some('a'));
        assert_eq!(input.character(0xdc01), None);
        DESKTOP_HWND.set(42);
        unsafe {
            wnd_proc(hwnd(42), WM_CHAR, WPARAM(0xd83e), LPARAM(0));
            wnd_proc(hwnd(42), WM_KILLFOCUS, WPARAM(0), LPARAM(0));
            wnd_proc(hwnd(42), WM_CHAR, WPARAM(0xdded), LPARAM(0));
            assert!(next_event().is_none());
            let probe = wnd_proc(
                hwnd(42),
                WM_UNICHAR,
                WPARAM(UNICODE_NOCHAR as usize),
                LPARAM(0),
            );
            assert_eq!(probe.0, 1);
            wnd_proc(hwnd(42), WM_UNICHAR, WPARAM('🧭' as usize), LPARAM(0));
        }
        assert!(matches!(next_event(), Some(WinEvent::Char('🧭'))));
        assert!(next_event().is_none());
        DESKTOP_HWND.set(0);
    }

    #[test]
    fn modal_keys_do_not_repeat_or_handle_alt_function_keys() {
        DESKTOP_HWND.set(42);
        unsafe {
            for key in [0x72, 0x75, 0x0d, 0x20] {
                wnd_proc(hwnd(42), WM_KEYDOWN, WPARAM(key), LPARAM(1 << 30));
            }
            for key in [0x72, 0x75] {
                wnd_proc(hwnd(42), WM_SYSKEYDOWN, WPARAM(key), LPARAM(0));
            }
            assert!(next_event().is_none());
            wnd_proc(hwnd(42), WM_KEYDOWN, WPARAM(0x75), LPARAM(0));
        }
        DESKTOP_HWND.set(0);
        assert!(matches!(next_event(), Some(WinEvent::KeyDown(0x75))));
        assert!(next_event().is_none());
    }

    #[test]
    fn ime_navigation_does_not_also_select_or_launch_a_result() {
        DESKTOP_HWND.set(42);
        unsafe {
            wnd_proc(hwnd(42), WM_IME_STARTCOMPOSITION, WPARAM(0), LPARAM(0));
            for key in [0x25, 0x27, 0x08, 0x1b, 0x0d] {
                wnd_proc(hwnd(42), WM_KEYDOWN, WPARAM(key), LPARAM(0));
            }
            assert!(next_event().is_none());
            wnd_proc(hwnd(42), WM_IME_ENDCOMPOSITION, WPARAM(0), LPARAM(0));
            wnd_proc(hwnd(42), WM_KEYDOWN, WPARAM(0x0d), LPARAM(0));
        }
        DESKTOP_HWND.set(0);
        assert!(matches!(next_event(), Some(WinEvent::KeyDown(0x0d))));
        assert!(next_event().is_none());
    }

    #[test]
    fn only_unexpected_capture_loss_cancels_desktop_input() {
        // Exercise message routing without creating a desktop or capturing a mouse.
        DESKTOP_HWND.set(42);
        for intentional in [true, false] {
            RELEASING_DESKTOP_CAPTURE.set(intentional);
            unsafe {
                wnd_proc(hwnd(42), WM_CAPTURECHANGED, WPARAM(0), LPARAM(0));
            }
            if !intentional {
                assert!(matches!(next_event(), Some(WinEvent::DesktopCaptureLost)));
            }
            assert!(next_event().is_none());
        }
        DESKTOP_HWND.set(0);
    }
}
