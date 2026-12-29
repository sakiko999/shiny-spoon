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
use deck_core::shell::{ShellJournal, TaskbarSnapshot};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, PtInRect, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST,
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
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    PeekMessageW, PostMessageW, ShowWindowAsync, GWL_EXSTYLE, GW_HWNDPREV, HWND_BOTTOM, HWND_TOP,
    MSG, PM_NOREMOVE, PM_QS_SENDMESSAGE, SW_HIDE, SW_SHOWNA, WINDOW_EX_STYLE, WM_COMMAND,
    WS_EX_TOPMOST,
};

const STATE_FILE_NAME: &str = "native_shell_state.json";
const EXPLORER_SHOW_DESKTOP_CMD: usize = 407;

/// Guards against late async re-hide jobs once teardown or restoration begins.
static RESTORING: AtomicBool = AtomicBool::new(true);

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

fn state_file_path() -> PathBuf {
    data_dir().join(STATE_FILE_NAME)
}

fn active_journal() -> Option<ShellJournal> {
    if RESTORING.load(Ordering::SeqCst) {
        return None;
    }
    ShellJournal::read(&state_file_path()).ok().flatten()
}

fn owns_taskbar() -> bool {
    active_journal().is_some_and(|state| state.taskbar_hidden)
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
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 }
}

fn taskbar_device(bar: HWND) -> io::Result<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        let mon = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(mon, &mut info.monitorInfo).as_bool() {
            return Err(io::Error::last_os_error());
        }
    }
    let len = info
        .szDevice
        .iter()
        .position(|v| *v == 0)
        .unwrap_or(info.szDevice.len());
    if len == 0 {
        return Err(io::Error::other("Cannot identify taskbar monitor"));
    }
    Ok(String::from_utf16_lossy(&info.szDevice[..len]))
}

fn taskbar_snapshot() -> io::Result<TaskbarSnapshot> {
    let bars = explorer_taskbar_windows();
    if !bars
        .iter()
        .any(|&bar| window_class_name(bar) == "Shell_TrayWnd")
    {
        return Err(io::Error::other("Explorer taskbar is unavailable"));
    }
    let mut visibility = std::collections::BTreeMap::new();
    for bar in bars {
        let visible = unsafe { IsWindowVisible(bar).as_bool() };
        if visibility.insert(taskbar_device(bar)?, visible).is_some() {
            return Err(io::Error::other("Ambiguous taskbar monitor"));
        }
    }
    Ok(TaskbarSnapshot {
        state: query_explorer_appbar_state(),
        visibility,
    })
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

/// Pump only sent messages while waiting for Explorer IPC on the shell thread.
/// A timeout never grants permission to take over a surface.
fn shell_call<T: Send + 'static>(
    timeout: Duration,
    job: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (done_tx, done_rx) = channel();
    enqueue_shell_job(move || {
        let _ = done_tx.send(job());
    });
    let start = Instant::now();
    loop {
        match done_rx.recv_timeout(Duration::from_millis(5)) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) if start.elapsed() < timeout => unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
            },
            Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

/// An inaccessible or invalid journal also blocks starting a new takeover.
pub fn has_pending_restore() -> bool {
    !matches!(ShellJournal::read(&state_file_path()), Ok(None))
}

/// Save the original Explorer state before any visibility or AppBar changes.
/// The worker doing disk I/O cannot proceed to hiding on its own after a timeout.
pub fn hide_native_shell(hide_taskbar: bool, hide_desktop_icons: bool) -> io::Result<()> {
    if !hide_taskbar && !hide_desktop_icons {
        return Ok(());
    }
    RESTORING.store(false, Ordering::SeqCst);
    let saved = shell_call(Duration::from_secs(3), move || {
        let bars = hide_taskbar.then(taskbar_snapshot).transpose()?;
        let icons = if hide_desktop_icons {
            let desktop = find_desktop_shell_handles()
                .ok_or_else(|| io::Error::other("Explorer desktop is unavailable"))?;
            Some(unsafe { IsWindowVisible(desktop.list_view).as_bool() })
        } else {
            None
        };
        ShellJournal::prepare(&state_file_path(), bars, icons)
    });
    if let Err(error) = saved {
        RESTORING.store(true, Ordering::SeqCst);
        return Err(error);
    }
    if RESTORING.load(Ordering::SeqCst) {
        return Err(io::Error::other("Shell restoration is in progress"));
    }
    rehide_after_explorer_restart(hide_taskbar, hide_desktop_icons);
    Ok(())
}

pub fn rehide_taskbar() {
    if owns_taskbar() {
        hide_taskbar_windows_now();
    }
}

pub fn rehide_desktop_icons() {
    if active_journal().is_some_and(|state| state.desktop_icons_hidden) {
        hide_desktop_icons_now();
    }
}

/// Re-read the claim on the worker. A queued restart must never re-hide
/// a surface which Settings just released or which has no recovery record.
pub fn rehide_after_explorer_restart(hide_taskbar: bool, hide_desktop_icons: bool) {
    enqueue_shell_job(move || {
        let Some(state) = active_journal() else {
            return;
        };
        if hide_desktop_icons && state.desktop_icons_hidden {
            hide_desktop_icons_now();
        }
        if hide_taskbar && state.taskbar_hidden {
            hide_taskbar_windows_now();
            if query_explorer_appbar_state() & ABS_AUTOHIDE == 0 {
                set_explorer_appbar_state(ABS_AUTOHIDE);
                hide_taskbar_windows_now();
            }
        }
    });
}

fn restore_visibility(window: HWND, visible: bool) -> bool {
    unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return false;
        }
        if IsWindowVisible(window).as_bool() == visible {
            return true;
        }
        let _ = ShowWindowAsync(window, if visible { SW_SHOWNA } else { SW_HIDE });
    }
    false
}

/// ShowWindowAsync merely queues a request. Confirm the resulting state on
/// live Explorer handles before clearing either part of the durable claim.
fn restore(taskbar_only: bool) -> io::Result<bool> {
    let path = state_file_path();
    let Some(state) = ShellJournal::read(&path)? else {
        return Ok(true);
    };
    let need_icons = !taskbar_only && state.desktop_icons_hidden;
    let mut bars_ok = !state.taskbar_hidden;
    let mut icons_ok = !need_icons;
    let mut settle = state.taskbar_state & ABS_AUTOHIDE != 0;
    if !bars_ok && !explorer_taskbar_windows().is_empty() {
        set_explorer_appbar_state(state.taskbar_state);
    }
    for attempt in 0..=20 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !bars_ok {
            let bars = explorer_taskbar_windows();
            let mut confirmed = bars
                .iter()
                .any(|&bar| window_class_name(bar) == "Shell_TrayWnd");
            for bar in bars {
                confirmed &= taskbar_device(bar)
                    .is_ok_and(|key| restore_visibility(bar, state.taskbar_was_visible(&key)));
            }
            bars_ok = confirmed
                && (query_explorer_appbar_state() ^ state.taskbar_state) & ABS_AUTOHIDE == 0;
        }
        if bars_ok && state.taskbar_hidden && settle {
            settle = false;
            // Keep the journal until Explorer has also applied this workaround.
            if settle_taskbar_autohide() {
                bars_ok = false;
            }
        }
        if !icons_ok {
            icons_ok = find_desktop_shell_handles()
                .is_some_and(|h| restore_visibility(h.list_view, state.desktop_icons_were_visible));
        }
        if bars_ok && icons_ok {
            break;
        }
    }
    let restored_bar = state.taskbar_hidden && bars_ok;
    state.finish(&path, restored_bar, need_icons && icons_ok)?;
    Ok(bars_ok && icons_ok)
}

pub fn restore_taskbar_only_async(timeout: Duration) -> bool {
    shell_call(timeout, || restore(true)).unwrap_or(false)
}

pub fn restore_all_async(timeout: Duration) -> bool {
    RESTORING.store(true, Ordering::SeqCst);
    shell_call(timeout, || restore(false)).unwrap_or(false)
}

pub fn restore_all_blocking() -> io::Result<bool> {
    RESTORING.store(true, Ordering::SeqCst);
    restore(false)
}

/// Unstick an Explorer auto-hide taskbar only while restoring a recorded bar.
fn settle_taskbar_autohide() -> bool {
    let state = query_explorer_appbar_state();
    if state & ABS_AUTOHIDE == 0 {
        return false;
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
    stuck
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
    callback_msg: u32,
    registered: Arc<AtomicBool>,
}

impl WorkAreaStrip {
    pub fn new(owner_hwnd: isize, callback_msg: u32) -> Self {
        Self {
            owner_hwnd,
            callback_msg,
            registered: Arc::new(AtomicBool::new(false)),
        }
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
        let callback = self.callback_msg;
        let registered = Arc::clone(&self.registered);
        enqueue_shell_job(move || {
            if !owns_taskbar() || !unsafe { IsWindow(Some(hwnd(owner))).as_bool() } {
                return;
            }
            let mut abd = appbar_data(hwnd(owner));
            if !registered.load(Ordering::Acquire) {
                abd.uCallbackMessage = callback;
                // Explorer may not yet accept new AppBars on TaskbarCreated.
                if unsafe { SHAppBarMessage(ABM_NEW, &mut abd) } == 0 {
                    return;
                }
                registered.store(true, Ordering::Release);
            }
            abd.uEdge = ABE_BOTTOM;
            abd.rc = rc;
            unsafe {
                if SHAppBarMessage(ABM_SETPOS, &mut abd) == 0 {
                    SHAppBarMessage(ABM_REMOVE, &mut abd);
                    registered.store(false, Ordering::Release);
                }
            }
        });
    }

    /// Returns true if the monitor's current work area still intrudes into our reserved bottom strip.
    pub fn is_uncovered(&self, m: &MonitorInfo, bottom_px: i32) -> bool {
        if bottom_px <= 0 {
            return false;
        }
        if !self.registered.load(Ordering::Acquire) {
            return true;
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
        let registered = Arc::clone(&self.registered);
        enqueue_shell_job(move || {
            if !registered.swap(false, Ordering::AcqRel) {
                return;
            }
            let mut abd = appbar_data(hwnd(owner));
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
        });
    }
}
