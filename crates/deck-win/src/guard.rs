//! CLI command parsing, single-instance locking, and detached crash-safe watchdog.
//!
//! Spawning uses a two-stage trampoline (`main` -> `--guard <pid>` -> `--watch <pid>`)
//! with `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`. Because `--guard` exits
//! immediately after launching `--watch`, the watchdog is detached from SmoothDeck's
//! process tree and survives even Task Manager's "End process tree", guaranteeing that
//! both the native Windows taskbar and desktop icons are always restored.

use crate::shell_native;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetExitCodeProcess, OpenMutexW, OpenProcess,
    SetProcessWorkingSetSize, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};

/// Process exit code emitted when a Rust panic unwinds to `main`.
pub const PANIC_EXIT_CODE: u32 = 101;

const BASE_MUTEX_NAME: &str = "Local\\SmoothDeckSingleInstance";
const NTSTATUS_ERROR_THRESHOLD: u32 = 0xC000_0000;
const MIN_CRASH_UPTIME: Duration = Duration::from_secs(60);

/// Parsed command-line mode for `smoothdeck.exe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliCommand {
    Run { trial: bool },
    Restore,
    RecoverLayout,
    Quit,
    Guard { pid: u32 },
    Watch { pid: u32 },
    Help,
    Version,
}

/// Parses command-line arguments (excluding `argv[0]`).
pub fn parse_cli(args: &[String]) -> Result<CliCommand, String> {
    let first = args.first().map(String::as_str).unwrap_or("");
    match first {
        "" => Ok(CliCommand::Run { trial: false }),
        "--try" => Ok(CliCommand::Run { trial: true }),
        "--restore" => Ok(CliCommand::Restore),
        "--recover-layout" if args.len() == 1 => Ok(CliCommand::RecoverLayout),
        "--quit" => Ok(CliCommand::Quit),
        "--guard" => {
            let pid = args
                .get(1)
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| "Missing or invalid PID for --guard".to_string())?;
            Ok(CliCommand::Guard { pid })
        }
        "--watch" => {
            let pid = args
                .get(1)
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| "Missing or invalid PID for --watch".to_string())?;
            Ok(CliCommand::Watch { pid })
        }
        "--help" | "-h" | "/?" => Ok(CliCommand::Help),
        "--version" | "-V" => Ok(CliCommand::Version),
        other => Err(format!("Unknown option: {other}\n\n{}", usage_text())),
    }
}

/// Human-readable CLI help text.
pub fn usage_text() -> &'static str {
    "SmoothDeck - Windows 11 Bento Desktop & Glass Taskbar\n\
     \n\
     Usage: smoothdeck [option]\n\
       (none)      Launch Desktop + Glass Taskbar, or toggle existing instance\n\
       --try       Safe trial mode (does NOT hide native taskbar or desktop icons)\n\
       --restore   Immediately restore native Windows taskbar and desktop icons\n\
       --recover-layout  Recover a missing or corrupt board from local backups\n\
       --quit      Gracefully exit the running SmoothDeck instance\n\
       --version   Print version information\n\
       --help      Show this help message"
}

/// Attaches stdout/stderr to the launching terminal when running as a GUI-subsystem binary.
pub fn attach_parent_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn instance_mutex_name() -> HSTRING {
    match std::env::var_os("SMOOTHDECK_HOME") {
        Some(custom) => {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in custom.to_string_lossy().to_ascii_lowercase().bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            HSTRING::from(format!("{BASE_MUTEX_NAME}-{h:016x}"))
        }
        None => HSTRING::from(BASE_MUTEX_NAME),
    }
}

/// Holds the named single-instance kernel mutex for the lifetime of the primary process.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Attempts to claim the SmoothDeck single-instance mutex.
    /// Returns `None` if another instance already holds it.
    pub fn try_acquire() -> Option<Self> {
        let name = instance_mutex_name();
        unsafe {
            let handle = CreateMutexW(None, false, &name).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self { handle })
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = HANDLE::default();
        }
    }
}

/// Returns true if a primary SmoothDeck instance currently holds the single-instance mutex.
pub fn is_instance_running() -> bool {
    let name = instance_mutex_name();
    unsafe {
        if let Ok(h) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) {
            let _ = CloseHandle(h);
            true
        } else {
            false
        }
    }
}

fn spawn_detached(flag: &str, pid: u32) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let flags = CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0;
    let _ = Command::new(exe)
        .args([flag, &pid.to_string()])
        .creation_flags(flags)
        .spawn();
}

/// Launches the stage-1 watchdog trampoline for the current process.
pub fn start_watchdog() {
    spawn_detached("--guard", std::process::id());
}

/// Stage-1 trampoline: immediately spawns the detached stage-2 watcher and exits.
pub fn detach_trampoline(pid: u32) {
    spawn_detached("--watch", pid);
}

/// Stage-2 watchdog: blocks until `pid` terminates, then guarantees restoration of
/// both the native Windows taskbar and desktop icons.
pub fn watch_parent(pid: u32) {
    if pid == 0 {
        shell_native::restore_all_blocking();
        return;
    }

    let (exit_code, uptime) = unsafe {
        let Ok(proc) = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) else {
            // Parent already exited before we attached: restore immediately if no replacement is running.
            if !is_instance_running() {
                shell_native::restore_all_blocking();
            }
            return;
        };

        // Minimize RSS while idling in kernel wait.
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);

        let started = Instant::now();
        WaitForSingleObject(proc, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(proc, &mut code);
        let _ = CloseHandle(proc);
        (code, started.elapsed())
    };

    // If a replacement SmoothDeck instance is already running, let it manage the shell.
    if !is_instance_running() {
        shell_native::restore_all_blocking();
        std::thread::sleep(Duration::from_secs(2));
        if !is_instance_running() {
            shell_native::settle_taskbar_autohide();
        }
    }

    // Auto-relaunch only on an unexpected crash after stable runtime (never on user exit/kill).
    let unexpected_crash = exit_code == PANIC_EXIT_CODE || exit_code >= NTSTATUS_ERROR_THRESHOLD;
    if unexpected_crash && uptime > MIN_CRASH_UPTIME && !is_instance_running() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe).spawn();
        }
        return;
    }

    // If Explorer was unavailable during termination, keep retrying until Explorer returns
    // or another SmoothDeck instance takes ownership.
    for _ in 0..600 {
        if !shell_native::has_pending_restore() || is_instance_running() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
        shell_native::restore_all_blocking();
        if !shell_native::has_pending_restore() {
            std::thread::sleep(Duration::from_secs(2));
            shell_native::settle_taskbar_autohide();
            break;
        }
    }
}

/// Waits up to `timeout` for process `pid` to exit. Returns `true` when gone.
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    if pid == 0 {
        return true;
    }
    unsafe {
        let Ok(proc) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return true;
        };
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        let gone = WaitForSingleObject(proc, ms) == WAIT_OBJECT_0;
        let _ = CloseHandle(proc);
        gone
    }
}
