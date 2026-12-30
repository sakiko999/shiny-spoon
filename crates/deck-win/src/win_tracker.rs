//! Real-time running application window enumeration, WinEvent monitoring,
//! UAC-aware window actions, and fullscreen game/video detection.

use crate::shell_native::{query_process_path, window_class_name};
use crate::win_util::{hwnd, hwnd_id, take_pwstr};
use deck_core::taskbar::RunningWindow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, FindWindowExW, GetAncestor, GetForegroundWindow,
    GetLastActivePopup, GetMessageW, GetParent, GetPropW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, PeekMessageW,
    PostMessageW, PostThreadMessageW, SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GA_ROOTOWNER,
    GWL_EXSTYLE, GWL_STYLE, GW_OWNER, MSG, OBJID_WINDOW, PM_NOREMOVE, SC_CLOSE, SC_MINIMIZE,
    SW_MINIMIZE, SW_RESTORE, WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT, WM_SYSCOMMAND, WM_USER, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_MAXIMIZE, WS_POPUP,
    WS_THICKFRAME,
};

/// Host-window wake message posted when one or more `TrackerEvent`s arrive.
pub const WM_TRACKER_EVENT: u32 = WM_APP + 25;

const SHELL_SHOW_DEBOUNCE: Duration = Duration::from_millis(50);

/// Asynchronous notifications emitted by the background `SetWinEventHook` thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerEvent {
    WindowListChanged,
    ForegroundChanged(isize),
    ExplorerTaskbarShown,
    DesktopIconsShown,
}

#[derive(Clone)]
struct CachedOwner {
    // HWNDs can be reused between enumerations. Keep the outer frame identity,
    // even when the displayed executable belongs to a hosted CoreWindow.
    process_thread: (u32, u32),
    exe_path: String,
    aumid: Option<String>,
}

struct WatcherBus {
    host_hwnd: isize,
    queue: Mutex<VecDeque<TrackerEvent>>,
    wake_pending: AtomicBool,
}

impl WatcherBus {
    fn push(&self, event: TrackerEvent) {
        if let Ok(mut q) = self.queue.lock() {
            // Coalesce consecutive identical list/shell events to keep UI updates snappy.
            if q.back() == Some(&event) && !matches!(event, TrackerEvent::ForegroundChanged(_)) {
                return;
            }
            if let (TrackerEvent::ForegroundChanged(_), Some(TrackerEvent::ForegroundChanged(_))) =
                (event, q.back())
            {
                q.pop_back();
            }
            q.push_back(event);
        }
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(
                    Some(hwnd(self.host_hwnd)),
                    WM_TRACKER_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn drain(&self) -> Vec<TrackerEvent> {
        self.wake_pending.store(false, Ordering::Release);
        match self.queue.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

static ACTIVE_BUS: OnceLock<Mutex<Option<Arc<WatcherBus>>>> = OnceLock::new();

fn bus_slot() -> &'static Mutex<Option<Arc<WatcherBus>>> {
    ACTIVE_BUS.get_or_init(|| Mutex::new(None))
}

thread_local! {
    static LAST_TASKBAR_SHOW: Cell<Option<Instant>> = const { Cell::new(None) };
    static LAST_ICONS_SHOW: Cell<Option<Instant>> = const { Cell::new(None) };
}

unsafe extern "system" fn win_event_callback(
    _hook: HWINEVENTHOOK,
    event: u32,
    h: HWND,
    id_object: i32,
    id_child: i32,
    _thread_id: u32,
    _time_ms: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || h.is_invalid() {
        return;
    }

    let mapped = match event {
        EVENT_SYSTEM_FOREGROUND => Some(TrackerEvent::ForegroundChanged(hwnd_id(h))),
        EVENT_OBJECT_SHOW => classify_shell_show(h),
        EVENT_OBJECT_CLOAKED
        | EVENT_OBJECT_UNCLOAKED
        | EVENT_SYSTEM_MINIMIZESTART
        | EVENT_SYSTEM_MINIMIZEEND
        | EVENT_SYSTEM_MOVESIZEEND => Some(TrackerEvent::WindowListChanged),
        _ => None,
    };

    if let Some(ev) = mapped {
        if let Ok(guard) = bus_slot().lock() {
            if let Some(bus) = guard.as_ref() {
                bus.push(ev);
            }
        }
    }
}

fn classify_shell_show(h: HWND) -> Option<TrackerEvent> {
    let class = window_class_name(h);
    match class.as_str() {
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => {
            let now = Instant::now();
            let skip = LAST_TASKBAR_SHOW
                .get()
                .is_some_and(|prev| now.saturating_duration_since(prev) < SHELL_SHOW_DEBOUNCE);
            if skip {
                None
            } else {
                LAST_TASKBAR_SHOW.set(Some(now));
                Some(TrackerEvent::ExplorerTaskbarShown)
            }
        }
        "SysListView32" => {
            let parent = unsafe { GetParent(h) }.ok()?;
            if window_class_name(parent) != "SHELLDLL_DefView" {
                return None;
            }
            let now = Instant::now();
            let skip = LAST_ICONS_SHOW
                .get()
                .is_some_and(|prev| now.saturating_duration_since(prev) < SHELL_SHOW_DEBOUNCE);
            if skip {
                None
            } else {
                LAST_ICONS_SHOW.set(Some(now));
                Some(TrackerEvent::DesktopIconsShown)
            }
        }
        _ => None,
    }
}

/// Tracks running user windows, cached process/AUMID metadata, and background WinEvent hooks.
pub struct WindowTracker {
    owners: HashMap<isize, CachedOwner>,
    flashing: HashSet<isize>,
    bus: Option<Arc<WatcherBus>>,
    watcher_tid: u32,
    watcher_thread: Option<JoinHandle<()>>,
}

impl Default for WindowTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowTracker {
    pub fn new() -> Self {
        Self {
            owners: HashMap::new(),
            flashing: HashSet::new(),
            bus: None,
            watcher_tid: 0,
            watcher_thread: None,
        }
    }

    /// Starts the dedicated `SetWinEventHook` watcher thread reporting to `host_hwnd`.
    pub fn start_watching(&mut self, host_hwnd: isize) {
        if self.watcher_thread.is_some() {
            return;
        }
        let bus = Arc::new(WatcherBus {
            host_hwnd,
            queue: Mutex::new(VecDeque::new()),
            wake_pending: AtomicBool::new(false),
        });
        if let Ok(mut slot) = bus_slot().lock() {
            *slot = Some(bus.clone());
        }
        self.bus = Some(bus);

        let (tid_tx, tid_rx) = std::sync::mpsc::channel::<u32>();
        let handle = std::thread::Builder::new()
            .name("smoothdeck-winevent".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                // Force the OS to allocate this thread's message queue before publishing our TID
                // so an early Drop -> PostThreadMessageW(WM_QUIT) can never miss and deadlock join().
                let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                let tid = GetCurrentThreadId();
                let _ = tid_tx.send(tid);

                let ranges = [
                    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
                    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                    (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
                    (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW),
                ];
                let mut hooks = Vec::with_capacity(ranges.len());
                for (min_ev, max_ev) in ranges {
                    let hk = SetWinEventHook(
                        min_ev,
                        max_ev,
                        None,
                        Some(win_event_callback),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                    if !hk.is_invalid() {
                        hooks.push(hk);
                    }
                }

                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }

                for hk in hooks {
                    let _ = UnhookWinEvent(hk);
                }
            })
            .ok();

        if let Some(h) = handle {
            self.watcher_tid = tid_rx.recv_timeout(Duration::from_millis(500)).unwrap_or(0);
            self.watcher_thread = Some(h);
        }
    }

    /// Drains all pending `TrackerEvent`s queued since the last poll.
    pub fn poll_events(&self) -> Vec<TrackerEvent> {
        self.bus.as_ref().map_or_else(Vec::new, |b| b.drain())
    }

    /// Records or clears taskbar attention/flash state for `hwnd` (from `HSHELL_FLASH`).
    pub fn mark_flashing(&mut self, hwnd: isize, on: bool) {
        if on {
            self.flashing.insert(hwnd);
        } else {
            self.flashing.remove(&hwnd);
        }
    }

    pub fn owner_id(&self, hwnd: isize) -> Option<(u32, u32)> {
        self.owners.get(&hwnd).map(|owner| owner.process_thread)
    }

    /// Enumerates visible, non-cloaked top-level user application windows in Z-order (front to back).
    pub fn enumerate(
        &mut self,
        primary_mon_id: isize,
        mut on_owner_change: impl FnMut(isize),
    ) -> Vec<RunningWindow> {
        unsafe extern "system" fn collect_hwnd(h: HWND, lparam: LPARAM) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<HWND>);
            list.push(h);
            BOOL(1)
        }

        let mut raw_hwnds: Vec<HWND> = Vec::with_capacity(256);
        unsafe {
            let _ = EnumWindows(
                Some(collect_hwnd),
                LPARAM(&mut raw_hwnds as *mut _ as isize),
            );
        }

        let self_pid = unsafe { GetCurrentProcessId() };
        let fg = foreground_hwnd();
        let fg_root = root_owner(fg);
        if fg != 0 {
            self.flashing.remove(&fg);
        }
        if fg_root != 0 {
            self.flashing.remove(&fg_root);
        }

        let mut windows_out = Vec::with_capacity(32);
        let mut live_ids = HashSet::with_capacity(32);

        for h in raw_hwnds {
            let Some(identity) = taskbar_owner(h, self_pid) else {
                continue;
            };
            let title = read_window_title(h);
            if title.is_empty() {
                continue;
            }
            let id = hwnd_id(h);
            live_ids.insert(id);

            let owner = match self.owners.get(&id) {
                Some(cached)
                    if cached.process_thread == identity && !needs_owner_refresh(cached) =>
                {
                    cached.clone()
                }
                _ => {
                    if self
                        .owners
                        .get(&id)
                        .is_some_and(|old| old.process_thread != identity)
                    {
                        self.flashing.remove(&id);
                        on_owner_change(id);
                    }
                    let resolved = resolve_window_owner(h, identity);
                    self.owners.insert(id, resolved.clone());
                    resolved
                }
            };

            let mon_id = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST).0 as isize };
            let monitor_idx = usize::from(mon_id != primary_mon_id);
            let is_minimized = unsafe { IsIconic(h).as_bool() };
            let is_active = !is_minimized && (id == fg || id == fg_root);
            let is_flashing = !is_active && self.flashing.contains(&id);

            windows_out.push(RunningWindow {
                hwnd: id,
                title,
                exe_path: owner.exe_path,
                aumid: owner.aumid,
                is_active,
                is_minimized,
                is_flashing,
                monitor_idx,
            });
        }

        self.owners.retain(|id, _| live_ids.contains(id));
        self.flashing.retain(|id| live_ids.contains(id));
        windows_out
    }
}

impl Drop for WindowTracker {
    fn drop(&mut self) {
        if let Ok(mut slot) = bus_slot().lock() {
            *slot = None;
        }
        if self.watcher_tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.watcher_tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.watcher_thread.take() {
            let _ = handle.join();
        }
    }
}

fn is_cloaked(h: HWND) -> bool {
    let mut cloaked = 0u32;
    let ok = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
    };
    ok && cloaked != 0
}

fn is_click_through(ex: WINDOW_EX_STYLE) -> bool {
    ex.contains(WS_EX_TRANSPARENT) && ex.contains(WS_EX_LAYERED)
}

pub fn live_owner(id: isize) -> Option<(u32, u32)> {
    if id == 0 {
        return None;
    }
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut pid)) };
    (pid != 0 && tid != 0).then_some((pid, tid))
}

pub(crate) fn taskbar_owner(h: HWND, self_pid: u32) -> Option<(u32, u32)> {
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return None;
        }
        let (pid, tid) = live_owner(hwnd_id(h))?;
        if pid == self_pid {
            return None;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        if is_click_through(ex) {
            return None;
        }
        if !ex.contains(WS_EX_APPWINDOW) {
            if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
                return None;
            }
            if GetWindow(h, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()) {
                return None;
            }
        }
        if !GetPropW(h, w!("ITaskList_Deleted")).is_invalid() || is_cloaked(h) {
            return None;
        }
        let class = window_class_name(h);
        (!matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "ApplicationManager_ImmersiveShellWindow"
                | "MultitaskingViewFrame"
                | "ForegroundStaging"
        ))
        .then_some((pid, tid))
    }
}

fn read_window_title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
            .trim()
            .to_string()
    } else {
        String::new()
    }
}

fn query_window_aumid(h: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        let prop = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let pwstr = PropVariantToStringAlloc(&prop).ok()?;
        let text = take_pwstr(pwstr);
        (!text.is_empty()).then_some(text)
    }
}

fn query_process_aumid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let err = GetApplicationUserModelId(proc, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(proc);
        if err == ERROR_SUCCESS && len > 1 {
            // `len` includes the trailing NUL terminator.
            let slice = &buf[..(len as usize).saturating_sub(1)];
            let s = String::from_utf16_lossy(slice);
            (!s.is_empty()).then_some(s)
        } else {
            None
        }
    }
}

fn needs_owner_refresh(owner: &CachedOwner) -> bool {
    owner.aumid.is_none()
        && (owner.exe_path.is_empty()
            || owner
                .exe_path
                .to_ascii_lowercase()
                .ends_with("\\applicationframehost.exe"))
}

fn resolve_window_owner(h: HWND, process_thread: (u32, u32)) -> CachedOwner {
    unsafe {
        let mut pid = process_thread.0;

        // Packaged UWP/Store apps live inside an ApplicationFrameHost shell frame.
        // Inspect the hosted CoreWindow child to recover the true app process PID.
        if window_class_name(h) == "ApplicationFrameWindow" {
            if let Ok(core) = FindWindowExW(
                Some(h),
                None,
                w!("Windows.UI.Core.CoreWindow"),
                PCWSTR::null(),
            ) {
                if !core.is_invalid() {
                    let mut inner_pid = 0u32;
                    GetWindowThreadProcessId(core, Some(&mut inner_pid));
                    if inner_pid != 0 {
                        pid = inner_pid;
                    }
                }
            }
        }

        let aumid = query_window_aumid(h).or_else(|| query_process_aumid(pid));
        let exe_path = query_process_path(pid).unwrap_or_default();
        CachedOwner {
            process_thread,
            exe_path,
            aumid,
        }
    }
}

/// Returns the current foreground window handle as `isize` (`0` if none).
pub fn foreground_hwnd() -> isize {
    unsafe { hwnd_id(GetForegroundWindow()) }
}

/// Returns the root owner window of `h` (resolving owned dialogs back to their main window).
pub fn root_owner(h: isize) -> isize {
    if h == 0 {
        return 0;
    }
    let root = unsafe { GetAncestor(hwnd(h), GA_ROOTOWNER) };
    if root.is_invalid() {
        h
    } else {
        hwnd_id(root)
    }
}

/// Returns true if `h` belongs to the current SmoothDeck process.
pub fn is_own_window(h: isize) -> bool {
    if h == 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd(h), Some(&mut pid));
        pid != 0 && pid == GetCurrentProcessId()
    }
}

fn bring_to_foreground(target: HWND) {
    unsafe {
        // Sending a zero-delta mouse input packet satisfies Windows' foreground lock
        // when triggered from a non-activating taskbar click.
        let noop = [INPUT {
            r#type: INPUT_MOUSE,
            ..Default::default()
        }];
        if SendInput(&noop, std::mem::size_of::<INPUT>() as i32) == 1 {
            let _ = SetForegroundWindow(target);
        } else {
            SwitchToThisWindow(target, true);
        }
    }
}

/// Restores (if minimized) and activates `h`, handling elevated (UAC) windows gracefully.
pub fn activate_window(h: isize) {
    if h == 0 {
        return;
    }
    let w = hwnd(h);
    unsafe {
        if IsIconic(w).as_bool() && !ShowWindowAsync(w, SW_RESTORE).as_bool() {
            // Elevated target refused ShowWindowAsync: SwitchToThisWindow crosses UIPI.
            SwitchToThisWindow(w, true);
        }
        let popup = GetLastActivePopup(w);
        let target = if popup.is_invalid() { w } else { popup };
        bring_to_foreground(target);
    }
}

/// Minimizes `h`, falling back to `WM_SYSCOMMAND(SC_MINIMIZE)` for elevated windows.
pub fn minimize_window(h: isize) {
    if h == 0 {
        return;
    }
    let w = hwnd(h);
    unsafe {
        if !ShowWindowAsync(w, SW_MINIMIZE).as_bool() {
            let _ = PostMessageW(
                Some(w),
                WM_SYSCOMMAND,
                WPARAM(SC_MINIMIZE as usize),
                LPARAM(0),
            );
        }
    }
}

/// Requests a graceful window close (`WM_SYSCOMMAND SC_CLOSE`).
pub fn close_window(h: isize, expected: (u32, u32)) {
    // Recheck each original HWND immediately before posting. Other
    // windows can disappear while a large group is being closed.
    if live_owner(h) != Some(expected) {
        return;
    }
    unsafe {
        let _ = PostMessageW(
            Some(hwnd(h)),
            WM_SYSCOMMAND,
            WPARAM(SC_CLOSE as usize),
            LPARAM(0),
        );
    }
}

/// Returns true if Windows reports an exclusive Direct3D/Vulkan fullscreen application.
pub fn is_d3d_fullscreen() -> bool {
    unsafe {
        SHQueryUserNotificationState().is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
    }
}

fn is_fullscreen_geometry(
    class: &str,
    style: WINDOW_STYLE,
    zoomed: bool,
    win_rc: RECT,
    mon_rc: RECT,
) -> bool {
    if matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "XamlExplorerHostIslandWindow"
            | "IslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "ForegroundStaging"
            | "MultitaskingViewFrame"
    ) {
        return false;
    }

    // Normal maximized windows retain WS_THICKFRAME or WS_CAPTION; fullscreen browser videos
    // strip both while sometimes retaining WS_MAXIMIZE.
    let has_resize_frame = style.contains(WS_THICKFRAME);
    let is_maximized = zoomed || style.contains(WS_MAXIMIZE);
    if is_maximized && (has_resize_frame || style.contains(WS_CAPTION)) {
        return false;
    }
    if has_resize_frame && !style.contains(WS_POPUP) {
        return false;
    }

    win_rc.left <= mon_rc.left
        && win_rc.top <= mon_rc.top
        && win_rc.right >= mon_rc.right
        && win_rc.bottom >= mon_rc.bottom
}

/// If `fg_hwnd` is a fullscreen game or video covering an entire monitor, returns that `HMONITOR`.
pub fn fullscreen_monitor(fg_hwnd: isize) -> Option<isize> {
    if fg_hwnd == 0 {
        return None;
    }
    let w = hwnd(fg_hwnd);
    unsafe {
        if !IsWindowVisible(w).as_bool() || is_cloaked(w) {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongW(w, GWL_EXSTYLE) as u32);
        if is_click_through(ex) || ex.contains(WS_EX_NOACTIVATE) {
            return None;
        }
        let mut win_rc = RECT::default();
        GetWindowRect(w, &mut win_rc).ok()?;
        let mon = MonitorFromWindow(w, MONITOR_DEFAULTTONULL);
        if mon.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        let style = WINDOW_STYLE(GetWindowLongW(w, GWL_STYLE) as u32);
        let class = window_class_name(w);
        is_fullscreen_geometry(&class, style, IsZoomed(w).as_bool(), win_rc, info.rcMonitor)
            .then_some(mon.0 as isize)
    }
}

/// Returns true if `mon_id` is currently occluded by a fullscreen game or video.
pub fn is_monitor_fullscreen(mon_id: isize, fg_hwnd: isize) -> bool {
    if is_d3d_fullscreen() {
        return true;
    }
    fullscreen_monitor(fg_hwnd) == Some(mon_id)
}
