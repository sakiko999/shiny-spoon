//! Native Windows 11 shell takeover and crash-safe restoration.
//!
//! Manages hiding and restoring:
//! - Explorer's native taskbars (`Shell_TrayWnd` and `Shell_SecondaryTrayWnd`)
//! - Native desktop icons (`SHELLDLL_DefView` -> `SysListView32` via non-destructive
//!   `ShowWindowAsync`, compatible across Windows 11 22H2, 23H2, 24H2, and 26H2)
//! - AppBar work-area reservation (`WorkAreaStrip`) so maximized windows never overlap
//!   SmoothDeck's floating Glass Taskbar
//! - Desktop Z-order anchoring directly above Explorer's desktop host (`Progman` or
//!   raised `WorkerW`) so SmoothDeck stays below normal windows and survives `Win+D`.

use crate::win_util::{data_dir, hwnd, MonitorInfo};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, PtInRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABM_GETSTATE, ABM_NEW, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE,
    ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetCursorPos, GetShellWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, PeekMessageW,
    PostMessageW, ShowWindowAsync, GWL_EXSTYLE, GW_HWNDPREV, HWND_BOTTOM, HWND_TOP, MSG,
    PM_NOREMOVE, PM_QS_SENDMESSAGE, SW_HIDE, SW_SHOWNA, WINDOW_EX_STYLE, WM_COMMAND, WS_EX_TOPMOST,
};

const STATE_FILE_NAME: &str = "native_shell_state.json";
const EXPLORER_SHOW_DESKTOP_CMD: usize = 407;

/// Guards against late async re-hide jobs once teardown or restoration begins.
static RESTORING: AtomicBool = AtomicBool::new(false);

/// Key handles inside Windows Explorer's desktop window tree.
#[derive(Clone, Copy, Debug)]
pub struct DesktopShellHandles {
    /// Top-level window directly owning `SHELLDLL_DefView`: `Progman` on default and
    /// Windows 11 24H2+/26H2 raised desktops, or a top-level `WorkerW` on 22H2/23H2
    /// when a live-wallpaper/slideshow raised desktop is active.
    pub host_top: HWND,
    /// `SysListView32` (`FolderView`) window that paints native desktop icons.
    pub list_view: HWND,
}

/// Desired Z-order placement for SmoothDeck's persistent Desktop window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAnchor {
    /// Window is already slotted directly above the shell desktop host.
    AlreadyCorrect,
    /// Insert the Desktop window immediately after this HWND in Z-order.
    InsertAfter(HWND),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeShellState {
    taskbar_state: u32,
    taskbar_hidden: bool,
    desktop_icons_hidden: bool,
    desktop_icons_were_visible: bool,
}

impl Default for NativeShellState {
    fn default() -> Self {
        Self {
            taskbar_state: ABS_ALWAYSONTOP,
            taskbar_hidden: false,
            desktop_icons_hidden: false,
            desktop_icons_were_visible: true,
        }
    }
}

impl NativeShellState {
    fn to_json(self) -> String {
        format!(
            "{{\n  \"taskbar_state\": {},\n  \"taskbar_hidden\": {},\n  \"desktop_icons_hidden\": {},\n  \"desktop_icons_were_visible\": {}\n}}\n",
            self.taskbar_state,
            self.taskbar_hidden,
            self.desktop_icons_hidden,
            self.desktop_icons_were_visible
        )
    }

    fn from_json(src: &str) -> Self {
        let mut st = Self::default();
        if let Some(v) = parse_json_u32(src, "taskbar_state") {
            st.taskbar_state = v;
        }
        if let Some(v) = parse_json_bool(src, "taskbar_hidden") {
            st.taskbar_hidden = v;
        }
        if let Some(v) = parse_json_bool(src, "desktop_icons_hidden") {
            st.desktop_icons_hidden = v;
        }
        if let Some(v) = parse_json_bool(src, "desktop_icons_were_visible") {
            st.desktop_icons_were_visible = v;
        }
        st
    }
}

fn parse_json_value<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let quoted = format!("\"{key}\"");
    let idx = src.find(&quoted)?;
    let rest = &src[idx + quoted.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let end = after
        .find([',', '}', '\n', '\r', ' ', '\t'])
        .unwrap_or(after.len());
    Some(&after[..end])
}

fn parse_json_u32(src: &str, key: &str) -> Option<u32> {
    parse_json_value(src, key)?.parse::<u32>().ok()
}

fn parse_json_bool(src: &str, key: &str) -> Option<bool> {
    match parse_json_value(src, key)? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn state_file_path() -> PathBuf {
    data_dir().join(STATE_FILE_NAME)
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
}

fn read_state_file() -> Option<NativeShellState> {
    let text = fs::read_to_string(state_file_path()).ok()?;
    Some(NativeShellState::from_json(&text))
}

fn write_state_file(state: NativeShellState) -> std::io::Result<()> {
    write_atomic_file(&state_file_path(), state.to_json().as_bytes())
}

/// Returns the full Win32 executable path for `pid`, if accessible.
pub(crate) fn query_process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok();
        let _ = CloseHandle(proc);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

/// Returns the Win32 class name of `h`, or an empty string on error.
pub(crate) fn window_class_name(h: HWND) -> String {
    if h.is_invalid() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        String::new()
    }
}

fn is_explorer_process(pid: u32) -> bool {
    let Some(path) = query_process_path(pid) else {
        return false;
    };
    path.to_ascii_lowercase().ends_with("\\explorer.exe")
}

/// Enumerates all native Windows Explorer taskbar windows across monitors.
pub fn explorer_taskbar_windows() -> Vec<HWND> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut bars = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut after: Option<HWND> = None;
        while let Ok(h) = unsafe { FindWindowExW(None, after, class, PCWSTR::null()) } {
            if h.is_invalid() {
                break;
            }
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(h, Some(&mut pid));
            }
            if pid != self_pid && is_explorer_process(pid) {
                bars.push(h);
            }
            after = Some(h);
        }
    }
    bars
}

/// Discovers Explorer's desktop host, `SHELLDLL_DefView`, and `SysListView32` handles
/// safely across Windows 11 22H2, 23H2, 24H2, and 26H2.
pub fn find_desktop_shell_handles() -> Option<DesktopShellHandles> {
    unsafe {
        let shell = GetShellWindow();
        let progman_fallback = FindWindowW(w!("Progman"), PCWSTR::null()).ok();
        let progman = if !shell.is_invalid() {
            shell
        } else {
            progman_fallback?
        };

        // 1. Default & Windows 11 24H2+/26H2 raised desktop: SHELLDLL_DefView is directly under Progman.
        let mut host_top = progman;
        let mut def_view =
            FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).ok();

        // 2. Fallback if GetShellWindow differed from FindWindowW("Progman").
        if def_view.is_none() {
            if let Some(pm) = progman_fallback {
                if pm != progman {
                    if let Ok(dv) =
                        FindWindowExW(Some(pm), None, w!("SHELLDLL_DefView"), PCWSTR::null())
                    {
                        host_top = pm;
                        def_view = Some(dv);
                    }
                }
            }
        }

        // 3. Windows 11 22H2/23H2 raised desktop: SHELLDLL_DefView is reparented under a top-level WorkerW.
        if def_view.is_none() {
            let mut after: Option<HWND> = None;
            while let Ok(worker) = FindWindowExW(None, after, w!("WorkerW"), PCWSTR::null()) {
                if worker.is_invalid() {
                    break;
                }
                if let Ok(dv) =
                    FindWindowExW(Some(worker), None, w!("SHELLDLL_DefView"), PCWSTR::null())
                {
                    host_top = worker;
                    def_view = Some(dv);
                    break;
                }
                after = Some(worker);
            }
        }

        let def_view = def_view?;
        let list_view =
            FindWindowExW(Some(def_view), None, w!("SysListView32"), PCWSTR::null()).ok()?;
        Some(DesktopShellHandles {
            host_top,
            list_view,
        })
    }
}

/// Computes the exact Z-order anchor that places `desktop_hwnd` immediately ABOVE Explorer's
/// desktop host (`Progman` or raised `WorkerW`), keeping SmoothDeck below all normal windows
/// while remaining visible when `Win+D` raises the desktop host.
pub fn desktop_insert_after(desktop_hwnd: HWND) -> DesktopAnchor {
    let host_top = find_desktop_shell_handles()
        .map(|h| h.host_top)
        .or_else(|| {
            let s = unsafe { GetShellWindow() };
            (!s.is_invalid()).then_some(s)
        })
        .or_else(|| unsafe { FindWindowW(w!("Progman"), PCWSTR::null()).ok() });

    let Some(host_top) = host_top else {
        return DesktopAnchor::InsertAfter(HWND_BOTTOM);
    };

    unsafe {
        match GetWindow(host_top, GW_HWNDPREV) {
            Ok(prev) if prev == desktop_hwnd => DesktopAnchor::AlreadyCorrect,
            Ok(prev) if !prev.is_invalid() => {
                let ex = WINDOW_EX_STYLE(GetWindowLongW(prev, GWL_EXSTYLE) as u32);
                if ex.contains(WS_EX_TOPMOST) {
                    // Explorer raised host_top directly below topmost windows (Win+D) or no
                    // normal app windows exist: place at top of the non-topmost band.
                    DesktopAnchor::InsertAfter(HWND_TOP)
                } else {
                    // Normal window directly above host_top: slot between `prev` and `host_top`.
                    DesktopAnchor::InsertAfter(prev)
                }
            }
            _ => DesktopAnchor::InsertAfter(HWND_TOP),
        }
    }
}

fn appbar_data(h: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        ..Default::default()
    }
}

fn query_explorer_appbar_state() -> u32 {
    let mut abd = appbar_data(HWND::default());
    let raw = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32;
    if raw == 0 {
        ABS_ALWAYSONTOP
    } else {
        raw
    }
}

fn set_explorer_appbar_state(state: u32) {
    if let Some(primary) = explorer_taskbar_windows().into_iter().next() {
        let mut abd = appbar_data(primary);
        abd.lParam = LPARAM(state as isize);
        unsafe {
            SHAppBarMessage(ABM_SETSTATE, &mut abd);
        }
    }
}

fn hide_taskbar_windows_now() {
    for bar in explorer_taskbar_windows() {
        unsafe {
            if IsWindowVisible(bar).as_bool() {
                let _ = ShowWindowAsync(bar, SW_HIDE);
            }
        }
    }
}

fn hide_desktop_icons_now() {
    if let Some(handles) = find_desktop_shell_handles() {
        unsafe {
            if IsWindowVisible(handles.list_view).as_bool() {
                let _ = ShowWindowAsync(handles.list_view, SW_HIDE);
            }
        }
    }
}

fn enqueue_shell_job(job: impl FnOnce() + Send + 'static) {
    type ShellJob = Box<dyn FnOnce() + Send>;
    static WORKER: OnceLock<Sender<ShellJob>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = channel::<ShellJob>();
        let _ = std::thread::Builder::new()
            .name("smoothdeck-shell".into())
            .spawn(move || {
                while let Ok(task) = rx.recv() {
                    task();
                }
            });
        tx
    });
    let _ = tx.send(Box::new(job));
}

/// Waits for all queued `SHAppBarMessage` operations up to `timeout` while pumping
/// sent messages so cross-thread Explorer IPC cannot deadlock UI teardown.
pub fn wait_shell_idle(timeout: Duration) -> bool {
    let (done_tx, done_rx) = channel::<()>();
    enqueue_shell_job(move || {
        let _ = done_tx.send(());
    });
    let start = Instant::now();
    loop {
        match done_rx.recv_timeout(Duration::from_millis(5)) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Timeout) if start.elapsed() < timeout => unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            },
            Err(_) => return false,
        }
    }
}

/// Returns true if an active restore journal exists on disk.
pub fn has_pending_restore() -> bool {
    state_file_path().is_file()
}

/// Records original Explorer state atomically and hides the requested native shell surfaces.
pub fn hide_native_shell(hide_taskbar: bool, hide_desktop_icons: bool) {
    if !hide_taskbar && !hide_desktop_icons {
        return;
    }
    RESTORING.store(false, Ordering::SeqCst);
    enqueue_shell_job(move || {
        if RESTORING.load(Ordering::SeqCst) {
            return;
        }
        let desktop_handles = find_desktop_shell_handles();
        let mut st = read_state_file().unwrap_or_else(|| {
            let tb_state = query_explorer_appbar_state();
            let icons_visible = desktop_handles
                .map(|h| unsafe { IsWindowVisible(h.list_view).as_bool() })
                .unwrap_or(true);
            NativeShellState {
                taskbar_state: tb_state,
                taskbar_hidden: false,
                desktop_icons_hidden: false,
                desktop_icons_were_visible: icons_visible,
            }
        });

        let should_hide_icons = hide_desktop_icons && desktop_handles.is_some();
        st.taskbar_hidden |= hide_taskbar;
        st.desktop_icons_hidden |= should_hide_icons;
        if !st.taskbar_hidden && !st.desktop_icons_hidden {
            return;
        }
        if write_state_file(st).is_err() {
            return;
        }

        if should_hide_icons {
            hide_desktop_icons_now();
        }
        if hide_taskbar {
            hide_taskbar_windows_now();
            set_explorer_appbar_state(ABS_AUTOHIDE);
            hide_taskbar_windows_now();
        }
    });
}

/// Non-blocking re-hide when Explorer tries to show its taskbar again.
pub fn rehide_taskbar() {
    if RESTORING.load(Ordering::SeqCst) {
        return;
    }
    if read_state_file().is_some_and(|st| st.taskbar_hidden) {
        hide_taskbar_windows_now();
    }
}

/// Non-blocking re-hide when Explorer tries to show desktop `SysListView32` icons again.
pub fn rehide_desktop_icons() {
    if RESTORING.load(Ordering::SeqCst) {
        return;
    }
    if read_state_file().is_some_and(|st| st.desktop_icons_hidden) {
        hide_desktop_icons_now();
    }
}

/// Re-applies native hiding after Explorer restarts (`TaskbarCreated`).
pub fn rehide_after_explorer_restart(hide_taskbar: bool, hide_desktop_icons: bool) {
    if RESTORING.load(Ordering::SeqCst) || !has_pending_restore() {
        return;
    }
    if hide_desktop_icons {
        hide_desktop_icons_now();
    }
    if hide_taskbar {
        hide_taskbar_windows_now();
    }
    enqueue_shell_job(move || {
        if RESTORING.load(Ordering::SeqCst) || !has_pending_restore() {
            return;
        }
        if hide_desktop_icons {
            hide_desktop_icons_now();
        }
        if hide_taskbar {
            set_explorer_appbar_state(ABS_AUTOHIDE);
            hide_taskbar_windows_now();
        }
    });
}

/// Restores ONLY the native Windows taskbar (e.g. when disabling Glass Taskbar in Settings),
/// keeping native desktop icons hidden and preserving `desktop_icons_were_visible` in the journal.
pub fn restore_taskbar_only_async(timeout: Duration) {
    enqueue_shell_job(restore_taskbar_only_blocking);
    if !timeout.is_zero() {
        let _ = wait_shell_idle(timeout);
    }
}

fn restore_taskbar_only_blocking() {
    let Some(mut state) = read_state_file() else {
        return;
    };
    if !state.taskbar_hidden {
        return;
    }
    let bars = explorer_taskbar_windows();
    if bars.is_empty() {
        return;
    }
    for &bar in &bars {
        unsafe {
            let _ = ShowWindowAsync(bar, SW_SHOWNA);
        }
    }
    set_explorer_appbar_state(state.taskbar_state);
    state.taskbar_hidden = false;
    if state.desktop_icons_hidden {
        let _ = write_state_file(state);
    } else {
        let _ = fs::remove_file(state_file_path());
    }
    for &bar in &bars {
        unsafe {
            let _ = ShowWindowAsync(bar, SW_SHOWNA);
        }
    }
}

/// Restores native taskbar and desktop icons on the background shell thread, waiting up to `timeout`.
pub fn restore_all_async(timeout: Duration) {
    RESTORING.store(true, Ordering::SeqCst);
    enqueue_shell_job(restore_all_blocking);
    if !timeout.is_zero() {
        let _ = wait_shell_idle(timeout);
    }
}

/// Synchronously restores native desktop icons and Explorer taskbars from the persisted journal.
/// Safe to invoke from any process (`--restore`, watchdog, panic hook, or clean exit).
pub fn restore_all_blocking() {
    let Some(mut state) = read_state_file() else {
        return;
    };
    RESTORING.store(true, Ordering::SeqCst);

    let bars = explorer_taskbar_windows();
    let desktop = find_desktop_shell_handles();

    let need_taskbar = state.taskbar_hidden;
    let need_icons = state.desktop_icons_hidden && state.desktop_icons_were_visible;

    // Restore whichever half is currently available, and only delete the journal once
    // BOTH requested surfaces have been restored (handles partial Explorer restart cleanly).
    if need_icons {
        if let Some(handles) = desktop {
            unsafe {
                let _ = ShowWindowAsync(handles.list_view, SW_SHOWNA);
            }
            state.desktop_icons_hidden = false;
        }
    } else if state.desktop_icons_hidden {
        state.desktop_icons_hidden = false;
    }

    if need_taskbar && !bars.is_empty() {
        for &bar in &bars {
            unsafe {
                let _ = ShowWindowAsync(bar, SW_SHOWNA);
            }
        }
        set_explorer_appbar_state(state.taskbar_state);
        state.taskbar_hidden = false;
    }

    let still_pending = state.taskbar_hidden || state.desktop_icons_hidden;
    if still_pending {
        let _ = write_state_file(state);
    } else {
        let _ = fs::remove_file(state_file_path());
    }

    if need_taskbar && !bars.is_empty() {
        for &bar in &bars {
            unsafe {
                let _ = ShowWindowAsync(bar, SW_SHOWNA);
            }
        }
    }
    if need_icons {
        if let Some(handles) = find_desktop_shell_handles() {
            unsafe {
                let _ = ShowWindowAsync(handles.list_view, SW_SHOWNA);
            }
        }
    }
}

/// Unsticks an Explorer auto-hide taskbar that remained visible after restoration.
pub fn settle_taskbar_autohide() {
    if has_pending_restore() {
        return;
    }
    let state = query_explorer_appbar_state();
    if state & ABS_AUTOHIDE == 0 {
        return;
    }
    let stuck = unsafe {
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        explorer_taskbar_windows().into_iter().any(|bar| {
            if !IsWindowVisible(bar).as_bool() {
                return false;
            }
            let mut rc = RECT::default();
            if GetWindowRect(bar, &mut rc).is_err() {
                return false;
            }
            let mon = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut info).as_bool() {
                return false;
            }
            let m = info.rcMonitor;
            let bar_area =
                ((rc.right - rc.left).max(0) as i64) * ((rc.bottom - rc.top).max(0) as i64);
            let overlap_w = (rc.right.min(m.right) - rc.left.max(m.left)).max(0) as i64;
            let overlap_h = (rc.bottom.min(m.bottom) - rc.top.max(m.top)).max(0) as i64;
            bar_area > 0 && overlap_w * overlap_h * 2 > bar_area && !PtInRect(&rc, cursor).as_bool()
        })
    };
    if stuck {
        set_explorer_appbar_state(ABS_ALWAYSONTOP);
        set_explorer_appbar_state(state);
    }
}

/// Asks Explorer to toggle Show Desktop (minimize/restore normal windows).
/// Works even while `Shell_TrayWnd` is hidden.
pub fn toggle_show_desktop() -> bool {
    let Some(bar) = explorer_taskbar_windows().into_iter().next() else {
        return false;
    };
    unsafe {
        PostMessageW(
            Some(bar),
            WM_COMMAND,
            WPARAM(EXPLORER_SHOW_DESKTOP_CMD),
            LPARAM(0),
        )
        .is_ok()
    }
}

/// RAII Windows AppBar reservation along the bottom edge of a monitor.
/// Automatically released when dropped or if the owning process terminates.
pub struct WorkAreaStrip {
    owner_hwnd: isize,
}

impl WorkAreaStrip {
    pub fn new(owner_hwnd: isize, callback_msg: u32) -> Self {
        enqueue_shell_job(move || {
            let mut abd = appbar_data(hwnd(owner_hwnd));
            abd.uCallbackMessage = callback_msg;
            unsafe {
                SHAppBarMessage(ABM_NEW, &mut abd);
            }
        });
        Self { owner_hwnd }
    }

    pub fn set(&self, m: &MonitorInfo, bottom_px: i32) {
        let h = bottom_px.max(0);
        let rc = RECT {
            left: m.x,
            top: m.y + m.h - h,
            right: m.x + m.w,
            bottom: m.y + m.h,
        };
        let owner = self.owner_hwnd;
        enqueue_shell_job(move || {
            let mut abd = appbar_data(hwnd(owner));
            abd.uEdge = ABE_BOTTOM;
            abd.rc = rc;
            unsafe {
                SHAppBarMessage(ABM_SETPOS, &mut abd);
            }
        });
    }

    /// Returns true if the monitor's current work area still intrudes into our reserved bottom strip.
    pub fn is_uncovered(&self, m: &MonitorInfo, bottom_px: i32) -> bool {
        if bottom_px <= 0 {
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let ok = unsafe { GetMonitorInfoW(HMONITOR(m.id as *mut _), &mut info).as_bool() };
        ok && info.rcWork.bottom > m.y + m.h - bottom_px
    }
}

impl Drop for WorkAreaStrip {
    fn drop(&mut self) {
        let owner = self.owner_hwnd;
        enqueue_shell_job(move || {
            let mut abd = appbar_data(hwnd(owner));
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
        });
    }
}
