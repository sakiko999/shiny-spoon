#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod background;
mod hotkey;
mod icons;
mod scene;
mod shaders;
mod tray;
mod win_util;
mod window;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, RoInitialize,
    DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, RO_INIT_SINGLETHREADED,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

fn main() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    // Crash hook logs diagnostics to %LOCALAPPDATA%\SmoothDeck\crash.txt
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log = format!(
            "SmoothDeck {} panic:\n{info}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::backtrace::Backtrace::force_capture()
        );
        let _ = std::fs::write(win_util::data_dir().join("crash.txt"), log);
        prev_hook(info);
    }));

    // Single-instance guard: launching again toggles the existing instance.
    let _mutex = unsafe { CreateMutexW(None, false, w!("Local\\SmoothDeckSingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        window::notify_existing_instance();
        return;
    }

    if let Err(e) = start() {
        let _ = std::fs::write(
            win_util::data_dir().join("crash.txt"),
            format!("SmoothDeck startup error: {}\n", e.message()),
        );
        std::process::exit(1);
    }
}

fn start() -> windows::core::Result<()> {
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
    let mut app = app::App::new()?;
    app.run();
    Ok(())
}
