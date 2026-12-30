//! Profile-scoped IPC, exclusive Explorer takeover and crash recovery.
//! The watcher must open the parent process and shell lease and signal
//! readiness before any Explorer window may be hidden.

use crate::workspaces::Command as WorkspaceCommand;
use crate::{
    configuration::{CardCommand, FileAction},
    shell_native, win_util,
};
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::LazyLock;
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliCommand {
    Run { trial: bool },
    Restore,
    RecoverLayout,
    Theme(FileAction),
    Cards(CardCommand),
    Workspace(WorkspaceCommand),
    Diagnose,
    Quit,
    Guard { pid: u32 },
    Watch { pid: u32 },
    Help,
    Version,
}

fn argument_path(value: &str) -> bool {
    !value.trim().is_empty() && !value.starts_with('-') && !value.contains('\0')
}

/// Parses command-line arguments (excluding `argv[0]`).
pub fn parse_cli(args: &[String]) -> Result<CliCommand, String> {
    let first = args.first().map(String::as_str).unwrap_or("");
    match (first, args.len()) {
        ("", 0) => Ok(CliCommand::Run { trial: false }),
        ("--try", 1) => Ok(CliCommand::Run { trial: true }),
        ("--restore", 1) => Ok(CliCommand::Restore),
        ("--diagnose", 1) => Ok(CliCommand::Diagnose),
        ("--recover-layout", 1) => Ok(CliCommand::RecoverLayout),
        ("--theme-import" | "--theme-export", 2) if argument_path(&args[1]) => {
            let path = std::path::PathBuf::from(&args[1]);
            Ok(CliCommand::Theme(if first == "--theme-import" {
                FileAction::Import(path)
            } else {
                FileAction::Export(path)
            }))
        }
        ("--theme-restore", 1) => Ok(CliCommand::Theme(FileAction::Restore)),
        ("--theme-reset", 1) => Ok(CliCommand::Theme(FileAction::Reset)),
        ("--cards-install" | "--cards-export", 2) if argument_path(&args[1]) => {
            let path = (&args[1]).into();
            Ok(CliCommand::Cards(if first == "--cards-install" {
                CardCommand::Install(path)
            } else {
                CardCommand::Export(path)
            }))
        }
        ("--cards-list", 1) => Ok(CliCommand::Cards(CardCommand::List)),
        ("--cards-remove", 1) => Ok(CliCommand::Cards(CardCommand::Remove)),
        ("--workspace-inventory", 1) => Ok(CliCommand::Workspace(WorkspaceCommand::Inventory)),
        ("--workspace-plan", 3) if argument_path(&args[1]) && argument_path(&args[2]) => Ok(
            CliCommand::Workspace(WorkspaceCommand::Plan((&args[1]).into(), (&args[2]).into())),
        ),
        ("--workspace-preview" | "--workspace-apply" | "--workspace-capture", 2)
            if argument_path(&args[1]) =>
        {
            let path = std::path::PathBuf::from(&args[1]);
            Ok(CliCommand::Workspace(match first {
                "--workspace-preview" => WorkspaceCommand::Preview(path),
                "--workspace-capture" => WorkspaceCommand::Capture(path),
                _ => WorkspaceCommand::Apply(path),
            }))
        }
        ("--workspace-restore", 1) => Ok(CliCommand::Workspace(WorkspaceCommand::Restore)),
        ("--workspace-keep", 1) => Ok(CliCommand::Workspace(WorkspaceCommand::Keep)),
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
       --diagnose  Inspect this profile and print a read-only JSON report\n\
       --recover-layout  Recover a missing or corrupt board from local backups\n\
       --theme-import FILE  Import a local theme JSON after exiting SmoothDeck\n\
       --theme-export FILE  Export to a new JSON file\n\
       --theme-restore  Switch back to the previous theme\n\
       --theme-reset    Use system accent, spacing, motion and text defaults\n\
       --cards-install FILE  Install local cards after exiting SmoothDeck\n\
       --cards-list     Print counts without private text or checkmarks\n\
       --cards-export FILE  Export a self-contained pack to a new JSON file\n\
       --cards-remove   Remove cards and their local checkmarks\n\
       --workspace-inventory  Print current display and window bounds as JSON\n\
       --workspace-plan FILE INVENTORY  Plan offline from two JSON documents\n\
       --workspace-preview FILE  Preview changes to open windows\n\
       --workspace-capture FILE  Export unambiguous window positions to a new JSON file\n\
       --workspace-apply FILE  Move matching windows and retain undo information\n\
       --workspace-restore  Undo the last move without overwriting later user edits\n\
       --workspace-keep  Keep the current positions and discard this undo record\n\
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

/// Canonicalize the deepest existing ancestor so an alias of a new profile
/// has the same identity before and after its first save. Do not put a
/// verbatim path prefix into the IPC name or the stored background paths.
fn profile_key(path: &Path) -> String {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let resolved = full
        .ancestors()
        .find_map(|parent| {
            let path = parent.canonicalize().ok()?;
            Some(path.join(full.strip_prefix(parent).ok()?))
        })
        .unwrap_or(full);
    let path = resolved
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .replace('/', "\\")
        .to_lowercase();
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        return format!(r"\\{unc}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

fn suffix_for(path: &Path, default: &Path) -> String {
    let key = profile_key(path);
    if key == profile_key(default) {
        // Preserve the unsuffixed name used by existing default instances.
        return String::new();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("-{h:016x}")
}

fn profile_suffix() -> &'static str {
    static SUFFIX: LazyLock<String> =
        LazyLock::new(|| suffix_for(win_util::profile_dir(), &win_util::default_data_dir()));
    &SUFFIX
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

    pub fn try_workspace() -> Option<Self> {
        // Different profiles still share one Windows desktop.
        Self::create(w!("Local\\SmoothDeckWorkspaceMove"))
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
            vec!["--diagnose", "--restore"],
        ] {
            assert!(parse_cli(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
        }
        assert_eq!(
            parse_cli(&["--try".into()]),
            Ok(CliCommand::Run { trial: true })
        );
        assert_eq!(parse_cli(&["--diagnose".into()]), Ok(CliCommand::Diagnose));
        assert_eq!(parse_cli(&["--restore".into()]), Ok(CliCommand::Restore));
    }

    #[test]
    fn explicit_default_and_aliases_share_the_original_profile_identity() {
        let root = std::env::temp_dir().join(format!("deck-identity-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let default = root.join("SmoothDeck");
        let custom = root.join("自定义");
        let alias = root.join(r".\nested\..\SMOOTHDECK\");
        assert_eq!(suffix_for(&alias, &default), "");
        assert!(!default.exists());
        let before = suffix_for(&custom, &default);
        assert!(!before.is_empty());
        std::fs::create_dir(&custom).unwrap();
        std::fs::create_dir(&default).unwrap();
        assert_eq!(suffix_for(&alias, &default), "");
        assert_eq!(suffix_for(&default.canonicalize().unwrap(), &default), "");
        assert_eq!(suffix_for(&custom, &default), before);
        assert_eq!(suffix_for(&root.join("自定义/."), &default), before);
        assert_ne!(suffix_for(&root.join("other"), &default), before);
        std::fs::remove_dir_all(&root).unwrap();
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
