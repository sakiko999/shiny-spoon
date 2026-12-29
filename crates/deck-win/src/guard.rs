//! Profile-scoped IPC, exclusive Explorer takeover and crash recovery.
//! The watcher must open the parent process and shell lease and signal
//! readiness before any Explorer window may be hidden.

use crate::shell_native;
use std::io;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::time::Duration;
use windows::core::{w, Owned, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcess, OpenEventW, OpenMutexW, OpenProcess, SetEvent,
    SetProcessWorkingSetSize, WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};

pub const PANIC_EXIT_CODE: u32 = 101;
const BASE_MUTEX_NAME: &str = "Local\\SmoothDeckSingleInstance";
const SHELL_LEASE: PCWSTR = w!("Local\\SmoothDeckNativeShell");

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
    match (first, args.len()) {
        ("", 0) => Ok(CliCommand::Run { trial: false }),
        ("--try", 1) => Ok(CliCommand::Run { trial: true }),
        ("--restore", 1) => Ok(CliCommand::Restore),
        ("--recover-layout", 1) => Ok(CliCommand::RecoverLayout),
        ("--quit", 1) => Ok(CliCommand::Quit),
        ("--guard" | "--watch", 2) => {
            let pid = args[1]
                .parse::<u32>()
                .ok()
                .filter(|pid| *pid > 0)
                .ok_or_else(|| format!("Invalid PID for {first}"))?;
            if first == "--guard" {
                Ok(CliCommand::Guard { pid })
            } else {
                Ok(CliCommand::Watch { pid })
            }
        }
        ("--help" | "-h" | "/?", 1) => Ok(CliCommand::Help),
        ("--version" | "-V", 1) => Ok(CliCommand::Version),
        _ => Err(format!("Invalid arguments.\n\n{}", usage_text())),
    }
}

/// Human-readable CLI help text.
pub fn usage_text() -> &'static str {
    "SmoothDeck - Windows 11 Bento Desktop & Glass Taskbar\n\
     \n\
     Usage: smoothdeck [option]\n\
       (none)      Launch Desktop + Glass Taskbar, or toggle existing instance\n\
       --try       Safe trial mode (does NOT hide native taskbar or desktop icons)\n\
       --restore   Quit this profile and restore pending native desktop state\n\
       --recover-layout  Recover a missing or corrupt board from local backups\n\
       --quit      Gracefully exit the running SmoothDeck instance\n\
       --version   Print version information\n\
       --help      Show this help message\n\
     Ctrl+Alt+Shift+Q exits normal mode and restores Explorer."
}

/// Attaches stdout/stderr to the launching terminal when running as a GUI-subsystem binary.
pub fn attach_parent_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn profile_suffix() -> String {
    let Some(custom) = std::env::var_os("SMOOTHDECK_HOME") else {
        return String::new();
    };
    let path = std::path::absolute(&custom).unwrap_or_else(|_| custom.into());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .replace('/', "\\")
        .to_lowercase()
        .bytes()
    {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("-{h:016x}")
}

fn instance_mutex_name() -> HSTRING {
    HSTRING::from(format!("{BASE_MUTEX_NAME}{}", profile_suffix()))
}

pub fn host_title() -> HSTRING {
    HSTRING::from(format!("SmoothDeck Host{}", profile_suffix()))
}

/// Holding the last handle keeps a named lease alive, including while the
/// watcher finishes recovery after an unclean exit.
pub struct SingleInstanceGuard {
    _handle: Owned<HANDLE>,
}

impl SingleInstanceGuard {
    fn create(name: PCWSTR) -> Option<Self> {
        unsafe {
            let handle = Owned::new(CreateMutexW(None, false, name).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(Self { _handle: handle })
        }
    }

    pub fn try_acquire() -> Option<Self> {
        Self::create(PCWSTR(instance_mutex_name().as_ptr()))
    }

    pub fn try_shell() -> Option<Self> {
        Self::create(SHELL_LEASE)
    }
}

pub fn is_instance_running() -> bool {
    unsafe {
        OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &instance_mutex_name())
            .map(|h| Owned::new(h))
            .is_ok()
    }
}

fn ready_event(pid: u32) -> HSTRING {
    HSTRING::from(format!("Local\\SmoothDeckWatcherReady-{pid}"))
}

fn spawn_detached(flag: &str, pid: u32) -> io::Result<Child> {
    Command::new(std::env::current_exe()?)
        .args([flag, &pid.to_string()])
        .creation_flags(CREATE_NEW_PROCESS_GROUP.0 | DETACHED_PROCESS.0)
        .spawn()
}

pub fn start_watchdog() -> io::Result<()> {
    let pid = std::process::id();
    let ready = unsafe {
        let event = Owned::new(CreateEventW(None, true, false, &ready_event(pid))?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(io::Error::other("Watcher readiness event already exists"));
        }
        event
    };
    let _trampoline = spawn_detached("--guard", pid)?;
    if unsafe { WaitForSingleObject(*ready, 5_000) } != WAIT_OBJECT_0 {
        return Err(io::Error::other("Recovery watcher did not report ready"));
    }
    Ok(())
}

pub fn detach_trampoline(pid: u32) -> io::Result<()> {
    spawn_detached("--watch", pid).map(drop)
}

/// The original process and the watcher hold the same lease. A second
/// profile cannot hide Explorer during crash recovery. Never relaunch the UI.
pub fn watch_parent(pid: u32) -> io::Result<()> {
    let (parent, _lease) = unsafe {
        let ready = Owned::new(OpenEventW(EVENT_MODIFY_STATE, false, &ready_event(pid))?);
        let parent = Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?);
        let lease = Owned::new(OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, SHELL_LEASE)?);
        SetEvent(*ready)?;
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        (parent, lease)
    };
    if unsafe { WaitForSingleObject(*parent, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    for attempt in 0..30 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        if !shell_native::has_pending_restore() || shell_native::restore_all_blocking()? {
            return Ok(());
        }
    }
    Err(io::Error::other("Explorer recovery timed out"))
}

pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    unsafe {
        let Ok(proc) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return GetLastError() == ERROR_INVALID_PARAMETER;
        };
        let proc = Owned::new(proc);
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        WaitForSingleObject(*proc, ms) == WAIT_OBJECT_0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_extra_options_and_invalid_watchers() {
        for args in [
            vec!["--try", "--restore"],
            vec!["--quit", "other"],
            vec!["--watch", "0"],
            vec!["--guard", "7", "8"],
            vec!["--recover-layout", "--try"],
        ] {
            assert!(parse_cli(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
        }
        assert_eq!(
            parse_cli(&["--try".into()]),
            Ok(CliCommand::Run { trial: true })
        );
        assert_eq!(parse_cli(&["--restore".into()]), Ok(CliCommand::Restore));
    }

    #[test]
    fn scoped_lease_excludes_a_second_owner_and_releases_on_drop() {
        let name = HSTRING::from(format!("Local\\SmoothDeckTest-{}", std::process::id()));
        let claim = || SingleInstanceGuard::create(PCWSTR(name.as_ptr()));
        let lease = claim().expect("test mutex");
        assert!(claim().is_none());
        drop(lease);
        assert!(claim().is_some());
    }
}
