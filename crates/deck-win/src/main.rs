#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod background;
mod guard;
mod hotkey;
mod icons;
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

use guard::{CliCommand, SingleInstanceGuard, PANIC_EXIT_CODE};
use std::panic::AssertUnwindSafe;
use std::time::Duration;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize, DQTAT_COM_STA,
    DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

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
            guard::detach_trampoline(pid);
        }
        CliCommand::Watch { pid } => {
            guard::watch_parent(pid);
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
        CliCommand::Restore => {
            guard::attach_parent_console();
            shell_native::restore_all_blocking();
            std::thread::sleep(Duration::from_millis(400));
            shell_native::settle_taskbar_autohide();
            println!("SmoothDeck: restored native Windows desktop icons and taskbar.");
        }
        CliCommand::Quit => {
            if let Some(pid) = window::send_ipc_command(window::IpcCommand::Quit) {
                let _ = guard::wait_for_exit(pid, Duration::from_secs(10));
            }
            if !guard::is_instance_running() && shell_native::has_pending_restore() {
                shell_native::restore_all_blocking();
            }
        }
        CliCommand::Run { trial } => run_primary(trial),
    }
}

fn run_primary(trial: bool) {
    let Some(_instance_guard) = SingleInstanceGuard::try_acquire() else {
        let _ = window::send_ipc_command(window::IpcCommand::Toggle);
        return;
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

    if !trial {
        // Recover any orphaned restore journal left behind by a prior unclean shutdown,
        // then start the detached two-stage watchdog before hiding any native chrome.
        if shell_native::has_pending_restore() {
            shell_native::restore_all_async(RESTORE_TIMEOUT);
        }
        guard::start_watchdog();
    }

    match std::panic::catch_unwind(AssertUnwindSafe(|| start(trial))) {
        Ok(Ok(())) => {
            if !trial {
                shell_native::restore_all_async(RESTORE_TIMEOUT);
            }
        }
        Ok(Err(e)) => {
            let _ = std::fs::write(
                win_util::data_dir().join("crash.txt"),
                format!("SmoothDeck startup error: {}\n", e.message()),
            );
            if !trial {
                shell_native::restore_all_async(RESTORE_TIMEOUT);
            }
            std::process::exit(1);
        }
        Err(_) => {
            if !trial {
                shell_native::restore_all_async(RESTORE_TIMEOUT);
            }
            std::process::exit(PANIC_EXIT_CODE as i32);
        }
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
