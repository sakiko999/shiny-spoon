#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod appearance;
mod apps;
mod background;
mod configuration;
mod guard;
mod hotkey;
mod icons;
mod power;
mod scene;
mod shaders;
mod shell_native;
mod taskbar_host;
mod taskbar_ui;
mod text;
mod tray;
mod win_tracker;
mod win_util;
mod window;
mod workspaces;

use guard::{CliCommand, SingleInstanceGuard, PANIC_EXIT_CODE};
use std::panic::AssertUnwindSafe;
use std::time::Duration;
use windows::core::{w, Error, HSTRING};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, DQTAT_COM_STA,
    DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};

const RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

fn main() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match guard::parse_cli(&args) {
        Ok(c) => c,
        Err(msg) => {
            guard::attach_parent_console();
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    match cmd {
        CliCommand::Help => {
            guard::attach_parent_console();
            println!("{}", guard::usage_text());
        }
        CliCommand::Version => {
            guard::attach_parent_console();
            println!("SmoothDeck {}", env!("CARGO_PKG_VERSION"));
        }
        CliCommand::Guard { pid } => {
            if guard::detach_trampoline(pid).is_err() {
                std::process::exit(1);
            }
        }
        CliCommand::Watch { pid } => {
            if guard::watch_parent(pid).is_err() {
                std::process::exit(1);
            }
        }
        CliCommand::Diagnose => {
            guard::attach_parent_console();
            let report = deck_core::diagnostics::ProfileReport::inspect(
                win_util::profile_dir(),
                guard::is_instance_running(),
            );
            println!("{}", report.json());
            if !report.ok() {
                std::process::exit(1);
            }
        }
        CliCommand::Workspace(command) => {
            guard::attach_parent_console();
            match workspaces::run(command) {
                Ok((json, success)) => {
                    println!("{json}");
                    if !success {
                        std::process::exit(1);
                    }
                }
                Err(error) => {
                    eprintln!("Workspace operation failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        CliCommand::Cards(action) => {
            guard::attach_parent_console();
            let Some(_lock) = SingleInstanceGuard::try_acquire() else {
                eprintln!(
                    "Cannot lock the profile. Use Cards in the tray or exit SmoothDeck first."
                );
                std::process::exit(1);
            };
            match configuration::cards(win_util::profile_dir(), &action) {
                Ok(summary) => println!("{summary}"),
                Err(error) => {
                    eprintln!("Cards operation failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        CliCommand::Theme(action) => {
            guard::attach_parent_console();
            let Some(_lock) = SingleInstanceGuard::try_acquire() else {
                eprintln!(
                    "Cannot lock the profile. Use Themes in the tray or exit SmoothDeck first."
                );
                std::process::exit(1);
            };
            if let Err(error) = configuration::theme(win_util::profile_dir(), &action) {
                eprintln!("Theme operation failed: {error}");
                std::process::exit(1);
            }
            println!("Theme operation completed.");
        }
        CliCommand::RecoverLayout => {
            guard::attach_parent_console();
            let Some(_lock) = SingleInstanceGuard::try_acquire() else {
                eprintln!(
                    "Cannot lock the profile. Close SmoothDeck before recovering the layout."
                );
                std::process::exit(1);
            };
            match deck_core::store::restore_board_backup(&win_util::board_path()) {
                Ok(source) => println!("Recovered layout from {}", source.display()),
                Err(error) => {
                    eprintln!("Layout recovery failed: {error}");
                    std::process::exit(1);
                }
            }
        }
        CliCommand::Restore | CliCommand::Quit => {
            guard::attach_parent_console();
            if let Err(message) = stop_profile(cmd == CliCommand::Restore) {
                eprintln!("SmoothDeck: {message}");
                std::process::exit(1);
            }
        }
        CliCommand::Run { trial } => {
            if let Err(error) = run_primary(trial) {
                let message = error.message();
                let _ = std::fs::write(
                    win_util::data_dir().join("crash.txt"),
                    format!("SmoothDeck startup error: {message}\n"),
                );
                report_error(&message);
                std::process::exit(1);
            }
        }
    }
}

fn stop_profile(restore: bool) -> Result<(), &'static str> {
    if guard::is_instance_running() {
        let pid = window::send_ipc_command(window::IpcCommand::Quit)
            .ok_or("Cannot reach this profile's host. Wait for startup and retry.")?;
        if !guard::wait_for_exit(pid, Duration::from_secs(10)) {
            return Err("SmoothDeck did not exit in time. Check the running instance.");
        }
    }
    let _profile = SingleInstanceGuard::try_acquire().ok_or("This profile is still in use.")?;
    if !shell_native::has_pending_restore() {
        return Ok(());
    }
    if !restore {
        return Err("Explorer recovery is pending. Run smoothdeck.exe --restore.");
    }
    // Let an exiting watcher finish first. Never compete with a live
    // replacement desktop in another profile.
    for _ in 0..20 {
        if !shell_native::has_pending_restore() {
            return Ok(());
        }
        if let Some(_lease) = SingleInstanceGuard::try_shell() {
            return if shell_native::restore_all_async(RESTORE_TIMEOUT) {
                Ok(())
            } else {
                Err("Recovery incomplete. Check Explorer and native_shell_state.json, then retry --restore.")
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("Another instance or recovery watcher still owns Explorer.")
}

fn report_error(message: &str) {
    unsafe {
        let _ = MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("SmoothDeck"),
            MB_ICONERROR,
        );
    }
}

fn shell_error(error: std::io::Error) -> Error {
    Error::new(E_FAIL, format!("Cannot safely take over Explorer. {error}\n\nCheck native_shell_state.json and run smoothdeck.exe --restore or use --try."))
}

fn run_primary(trial: bool) -> windows::core::Result<()> {
    let Some(_instance_guard) = SingleInstanceGuard::try_acquire() else {
        return window::send_ipc_command(window::IpcCommand::Toggle)
            .map(|_| ())
            .ok_or_else(|| Error::new(E_FAIL, "Profile is busy or inaccessible."));
    };
    let _lease = if trial {
        None
    } else {
        let shell = SingleInstanceGuard::try_shell().ok_or_else(|| {
            Error::new(
                E_FAIL,
                "Another instance or recovery watcher owns Explorer. Try --try.",
            )
        })?;
        if shell_native::has_pending_restore() && !shell_native::restore_all_async(RESTORE_TIMEOUT)
        {
            return Err(shell_error(std::io::Error::other(
                "Previous recovery is incomplete.",
            )));
        }
        guard::start_watchdog().map_err(shell_error)?;
        Some(shell)
    };

    // Crash hook writes diagnostics and triggers emergency native-shell restoration.
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log = format!(
            "SmoothDeck {} panic:\n{info}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::backtrace::Backtrace::force_capture()
        );
        let _ = std::fs::write(win_util::data_dir().join("crash.txt"), log);
        if !trial {
            shell_native::restore_all_async(RESTORE_TIMEOUT);
        }
        prev_hook(info);
    }));

    let result = std::panic::catch_unwind(AssertUnwindSafe(|| start(trial)));
    let recovered = trial || shell_native::restore_all_async(RESTORE_TIMEOUT);
    match result {
        Ok(Ok(())) if !recovered => Err(Error::new(
            E_FAIL,
            "Explorer recovery is pending. Run smoothdeck.exe --restore.",
        )),
        Ok(result) => result,
        Err(_) => std::process::exit(PANIC_EXIT_CODE as i32),
    }
}

fn start(trial: bool) -> windows::core::Result<()> {
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
    // Keep DispatcherQueueController alive for the entire Windows.UI.Composition event loop.
    let _queue = unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?
    };
    unsafe { OleInitialize(None)? };

    window::register_classes()?;
    taskbar_host::register_taskbar_classes()?;

    let mut app = app::App::new(trial)?;
    app.run();
    Ok(())
}
