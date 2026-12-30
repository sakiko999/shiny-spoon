//! The live adapter owns no application windows. A file may select an existing
//! eligible window but cannot supply a native handle, process ID, command or URL.
use crate::{guard::SingleInstanceGuard, shell_native, win_tracker, win_util, window};
use deck_core::workspace::{
    self, Bounds, Display, Inventory, Report, Window, WindowHost, WindowState, Workspace,
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};
use windows::core::{Owned, BOOL};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, IsHungAppWindow, IsIconic,
    IsZoomed, SendMessageTimeoutW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE, SMTO_ABORTIFHUNG,
    SMTO_BLOCK, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, WM_NULL, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_THICKFRAME,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Inventory,
    Plan(PathBuf, PathBuf),
    Preview(PathBuf),
    Capture(PathBuf),
    Apply(PathBuf),
    Restore,
    Keep,
}

fn error(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn started(pid: u32) -> Option<u64> {
    unsafe {
        let handle = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let (mut start, mut end, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        GetProcessTimes(*handle, &mut start, &mut end, &mut kernel, &mut user).ok()?;
        let stamp = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
        (stamp != 0).then_some(stamp)
    }
}

fn window_key(handle: isize, owner: (u32, u32), created: u64, class: &str, path: &str) -> String {
    deck_core::make_id(
        "window",
        &format!("{handle}:{owner:?}:{created}:{}:{class}{path}", class.len()),
    )
}

fn displays() -> io::Result<Vec<Display>> {
    unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let ids = &mut *(data.0 as *mut Vec<HMONITOR>);
        ids.push(h);
        BOOL(1)
    }
    let primary = win_util::monitor_primary().ok_or_else(|| error("No primary display"))?;
    let mut ids = Vec::<HMONITOR>::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM((&mut ids as *mut Vec<HMONITOR>) as isize),
        )
    };
    if !ok.as_bool() {
        return Err(error("Could not enumerate displays"));
    }
    let mut monitors = Vec::new();
    for h in ids {
        let m = win_util::monitor_info_from_hmonitor(h, None)
            .ok_or_else(|| error("Display metrics unavailable"))?;
        let (left, top, right, bottom) = m.work;
        let id = window::display_key(&m).unwrap_or_else(|| {
            deck_core::make_id("transient", &format!("{}:{}:{}:{}", m.x, m.y, m.w, m.h))
        });
        monitors.push(Display {
            id,
            primary: m.id == primary.id,
            work: Bounds(left, top, right, bottom),
        });
    }
    monitors.sort_by_key(|m| (!m.primary, m.work.0, m.work.1));
    Ok(monitors)
}

fn inspect(h: HWND) -> Option<Window> {
    unsafe {
        let owner = win_tracker::taskbar_owner(h, GetCurrentProcessId())?;
        let handle = win_util::hwnd_id(h);
        if GetWindowTextLengthW(h) == 0 {
            return None;
        }
        let path = shell_native::query_process_path(owner.0)?;
        let process = Path::new(&path).file_name()?.to_str()?.to_string();
        if !workspace::valid_process(&process) {
            return None;
        }
        let class = shell_native::window_class_name(h);
        if class.is_empty() {
            return None;
        }
        let id = window_key(handle, owner, started(owner.0)?, &class, &path);
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        let bounds = Bounds(r.left, r.top, r.right, r.bottom);
        if !bounds.valid() {
            return None;
        }
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let exstyle = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let state = if IsIconic(h).as_bool() {
            WindowState::Minimized
        } else if IsZoomed(h).as_bool() {
            WindowState::Maximized
        } else if (style & WS_CAPTION.0) != WS_CAPTION.0
            && win_tracker::fullscreen_monitor(handle).is_some()
        {
            WindowState::Fullscreen
        } else if style & WS_THICKFRAME.0 == 0
            || exstyle & (WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) != 0
            || !IsWindowEnabled(h).as_bool()
            || IsHungAppWindow(h).as_bool()
            || matches!(class.as_str(), "ApplicationFrameWindow" | "#32770")
            || process.eq_ignore_ascii_case("smoothdeck.exe")
        {
            WindowState::Protected
        } else {
            WindowState::Normal
        };
        if win_tracker::live_owner(handle) != Some(owner) {
            return None;
        }
        Some(Window {
            id,
            process,
            bounds,
            state,
        })
    }
}

#[derive(Default)]
struct Live {
    handles: HashMap<String, HWND>,
}

impl WindowHost for Live {
    fn inventory(&mut self) -> io::Result<Inventory> {
        unsafe extern "system" fn collect(h: HWND, data: LPARAM) -> BOOL {
            let handles = &mut *(data.0 as *mut Vec<HWND>);
            handles.push(h);
            BOOL(1)
        }
        self.handles.clear();
        let monitors = displays()?;
        let mut raw = Vec::<HWND>::new();
        unsafe {
            EnumWindows(Some(collect), LPARAM((&mut raw as *mut Vec<HWND>) as isize))
                .map_err(|_| error("Cannot enumerate desktop windows"))?;
        }
        let mut windows = Vec::new();
        for handle in raw {
            if let Some(w) = inspect(handle) {
                self.handles.insert(w.id.clone(), handle);
                windows.push(w);
            }
        }
        let result = Inventory {
            version: 1,
            displays: monitors,
            windows,
        };
        result.validate()?;
        Ok(result)
    }

    fn move_window(&mut self, expected: &Window, target: Bounds) -> io::Result<Bounds> {
        let handle = *self
            .handles
            .get(&expected.id)
            .ok_or_else(|| error("Window is no longer present"))?;
        if expected.state != WindowState::Normal
            || !target.valid()
            || !displays()?
                .iter()
                .any(|d| d.work.intersection(target).is_some())
        {
            return Err(error("No safe visible destination"));
        }
        unsafe {
            if SendMessageTimeoutW(
                handle,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                200,
                None,
            )
            .0 == 0
                || inspect(handle).as_ref() != Some(expected)
            {
                return Err(error("Window changed or stopped responding"));
            }
            // Synchronous positioning ensures rollback is never followed by
            // a delayed posted move from the original request.
            SetWindowPos(
                handle,
                None,
                target.0,
                target.1,
                target.width(),
                target.height(),
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            )
            .map_err(|_| error("Window manager refused the requested bounds"))?;
        }
        inspect(handle)
            .filter(|w| w.id == expected.id && w.process == expected.process)
            .map(|w| w.bounds)
            .ok_or_else(|| error("Window changed before readback"))
    }
}

fn record_path() -> PathBuf {
    win_util::profile_dir().join("workspace-state.json")
}

fn lease() -> io::Result<SingleInstanceGuard> {
    SingleInstanceGuard::try_workspace()
        .ok_or_else(|| error("Another workspace operation is in progress"))
}

pub fn preview(workspace: &Workspace) -> io::Result<Report> {
    workspace.preview(&Live::default().inventory()?)
}

pub fn capture(path: &Path) -> io::Result<()> {
    crate::configuration::export_destination(path)?;
    let inventory = Live::default().inventory()?;
    Workspace::capture(&inventory, "Captured workspace")?.export(path)
}

pub fn apply(workspace: &Workspace, confirmed: Option<&Report>) -> io::Result<Report> {
    let _guard = lease()?;
    workspace.apply(&record_path(), &mut Live::default(), confirmed)
}

pub fn restore() -> io::Result<Report> {
    let _guard = lease()?;
    workspace::restore(&record_path(), &mut Live::default())
}

pub fn keep() -> io::Result<Report> {
    let _guard = lease()?;
    workspace::keep(&record_path())
}

pub fn run(command: Command) -> io::Result<(String, bool)> {
    let report = match command {
        Command::Inventory => return Ok((Live::default().inventory()?.json()?, true)),
        Command::Plan(path, inventory) => {
            Workspace::open(&path)?.preview(&Inventory::open(&inventory)?)?
        }
        Command::Preview(path) => preview(&Workspace::open(&path)?)?,
        Command::Capture(path) => {
            capture(&path)?;
            return Ok((
                r#"{"version":1,"operation":"capture","success":true}"#.into(),
                true,
            ));
        }
        Command::Apply(path) => apply(&Workspace::open(&path)?, None)?,
        Command::Restore => restore()?,
        Command::Keep => keep()?,
    };
    Ok((report.json(), report.success))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::{parse_cli, CliCommand};

    #[test]
    fn hwnd_reuse_does_not_reuse_workspace_keys() {
        let key = window_key(1, (20, 30), 40, "window", r"C:\one.exe");
        for other in [
            window_key(2, (20, 30), 40, "window", r"C:\one.exe"),
            window_key(1, (21, 30), 40, "window", r"C:\one.exe"),
            window_key(1, (20, 31), 40, "window", r"C:\one.exe"),
            window_key(1, (20, 30), 41, "window", r"C:\one.exe"),
            window_key(1, (20, 30), 40, "dialog", r"C:\one.exe"),
            window_key(1, (20, 30), 40, "window", r"D:\one.exe"),
        ] {
            assert_ne!(key, other);
        }
        assert!(!key.contains("one.exe"));
    }

    #[test]
    fn offline_planning_is_separate_from_movement() {
        let parse =
            |args: &[&str]| parse_cli(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            parse(&["--workspace-plan", "plan.json", "windows.json"]).unwrap(),
            CliCommand::Workspace(Command::Plan("plan.json".into(), "windows.json".into()))
        );
        for args in [
            vec!["--workspace-plan", "plan.json"],
            vec!["--workspace-preview", "--workspace-apply"],
            vec!["--workspace-apply", "plan.json", "windows.json"],
            vec!["--workspace-restore", "extra"],
            vec!["--workspace-keep", "--try"],
            vec!["--workspace-capture", ""],
        ] {
            assert!(parse(&args).is_err());
        }
    }
}
