//! Main application state machine coordinating SmoothDeck's persistent Windows 11
//! Bento Desktop, floating Glass Taskbar, live window tracker, and native shell takeover.

use crate::apps::{discover_installed_apps, launch_app, launch_target, resolve_dropped_path};
use crate::hotkey::HotkeyManager;
use crate::icons::IconStore;
use crate::scene::{ContextCmd, ContextMenuState, DrawerMode, HitAction, Scene};
use crate::shell_native::{self, WorkAreaStrip};
use crate::taskbar_host::TaskbarWindowPair;
use crate::taskbar_ui::{TaskbarRenderState, TaskbarUi};
use crate::tray::{
    TrayIcon, CMD_BG_AURORA, CMD_BG_CRYSTAL, CMD_BG_CYBER, CMD_BG_GLASS, CMD_BG_LIVE,
    CMD_BG_NEBULA, CMD_BG_STUDIO, CMD_EDIT, CMD_QUIT, CMD_RESCAN, CMD_RESTORE_SHELL, CMD_SETTINGS,
    CMD_STARTUP, CMD_TOGGLE,
};
use crate::win_tracker::{self, TrackerEvent, WindowTracker};
use crate::win_util::{
    board_path, copy_to_backgrounds, monitor_for_window, monitor_primary, open_file_dialog,
    reduced_motion, set_startup, startup_enabled, system_accent_color, system_dark_theme,
    text_scale_factor, transparency_enabled, MonitorInfo,
};
use crate::window::{
    create_desktop_window, create_host_window, kill_timer, move_desktop, next_event,
    set_desktop_mode, set_timer, show_desktop_initial, sync_desktop_zorder, DesktopMode, MouseBtn,
    WinEvent, HSHELL_FLASH, HSHELL_RUDEAPPACTIVATED, TIMER_EDGE_FLIP, TIMER_FRAME,
    TIMER_LONG_PRESS, TIMER_REHIDE_FOLLOWUP, TIMER_SHELL_CHECK, TIMER_TASKBAR_CLOCK,
    TIMER_TASKBAR_TOOLTIP, TIMER_ZORDER_GUARD, WM_APPBAR,
};
use deck_core::edit::*;
use deck_core::layout::{pack_page_slots, resolve_drag_intent, DragIntent};
use deck_core::model::*;
use deck_core::search::{search_apps, SearchResult};
use deck_core::store::{format_hotkey, load_board, save_board};
use deck_core::taskbar::{
    build_chrome_context_menu, build_item_context_menu, merge_taskbar_entries, reserved_bottom_dip,
    RunningWindow, SystemButton, TaskbarEntry, TaskbarHit, TaskbarMenuCmd,
};
use smooth_motion::Motion;
use smooth_shapes::color::Color;
use smooth_shapes::rect;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, HSHELL_REDRAW, HSHELL_WINDOWACTIVATED,
    HSHELL_WINDOWCREATED, HSHELL_WINDOWDESTROYED, MSG,
};

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(lp_system_time: *mut SYSTEMTIME);
}

const VK_CONTROL_CODE: i32 = 0x11;
const SHELL_CHECK_MS: u32 = 1500;
const TOOLTIP_DWELL_MS: u32 = 220;

struct DragState {
    from: ItemLocation,
    item_id: String,
    is_folder: bool,
    last_x: f32,
    last_time: Instant,
    edge_dir: i32,
}

enum PressKind {
    Item {
        loc: ItemLocation,
        item_id: String,
        on_delete_badge: bool,
    },
    FolderHeader {
        page: usize,
        slot: usize,
        on_delete: bool,
        on_resize: bool,
    },
    FolderOverflow {
        page: usize,
        slot: usize,
    },
    SearchItem {
        idx: usize,
    },
}

struct PendingPress {
    kind: PressKind,
    start_dip: (f32, f32),
}

struct PendingTaskbarPress {
    hit: TaskbarHit,
    start_dip: (f32, f32),
    pin_index: Option<usize>,
    entry_key: Option<String>,
}

struct TaskbarPinDrag {
    from_pin_idx: usize,
    target_pin_idx: usize,
    last_x: f32,
    last_time: Instant,
}

struct ClockStrings {
    date_short: String,
    date_long: String,
    time_str: String,
    template_date: String,
    template_time: String,
    ms_until_next_minute: u32,
}

pub struct App {
    trial: bool,
    host: isize,
    desktop: isize,
    monitor: MonitorInfo,
    desktop_mode: DesktopMode,

    text_scale: f32,
    dark: bool,
    accent: Color,
    transparency: bool,
    use_24h: bool,

    scene: Scene,
    taskbar_pair: Option<TaskbarWindowPair>,
    taskbar_ui: Option<TaskbarUi>,
    work_area_strip: Option<WorkAreaStrip>,
    reserved_strip_px: i32,
    strip_updated_at: Option<Instant>,

    tracker: WindowTracker,
    running_windows: Vec<RunningWindow>,
    unpinned_order: Vec<String>,
    taskbar_entries: Vec<TaskbarEntry>,

    tray: TrayIcon,
    hotkey: HotkeyManager,
    icons: IconStore,
    board: Board,
    catalog: Vec<AppItem>,

    fullscreen_occluded: bool,
    appbar_fullscreen: bool,
    session_locked: bool,
    zorder_followups_left: u8,

    // Desktop interactive state
    current_page: usize,
    edit_mode: bool,
    search_query: String,
    search_focused: bool,
    search_results: Vec<SearchResult>,
    open_folder: Option<(usize, usize)>,
    editing_folder_card: Option<(usize, usize)>,
    folder_editing_title: bool,
    folder_title_draft: String,
    drawer: Option<DrawerMode>,
    drawer_scroll: f32,
    context_menu: Option<ContextMenuState>,
    context_target: Option<ItemLocation>,
    pending_press: Option<PendingPress>,
    dragging: Option<DragState>,
    dim_dragging: bool,
    last_cursor_dip: (f32, f32),

    // Taskbar interactive state
    taskbar_hovered: Option<TaskbarHit>,
    pending_tb_tooltip: Option<TaskbarHit>,
    pending_tb_press: Option<PendingTaskbarPress>,
    tb_pin_drag: Option<TaskbarPinDrag>,
    last_tb_cursor_dip: (f32, f32),

    dirty: bool,
    taskbar_dirty: bool,
    should_quit: bool,
}

fn layout_error(error: std::io::Error) -> windows::core::Error {
    let message = format!("Could not load or save {}. Back up the file and check its format and permissions before restarting SmoothDeck.\n\n{error}", board_path().display());
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let _ = MessageBoxW(
            None,
            &HSTRING::from(&message),
            windows::core::w!("SmoothDeck"),
            MB_ICONERROR,
        );
    }
    windows::core::Error::new(windows::Win32::Foundation::E_FAIL, message)
}

impl App {
    pub fn new(trial: bool) -> windows::core::Result<Self> {
        let mut board = load_board(&board_path()).map_err(layout_error)?;
        let host = create_host_window()?;
        let monitor = monitor_primary();
        let desktop = create_desktop_window(&monitor)?;

        let catalog = discover_installed_apps();
        populate_initial_board(&mut board, catalog.clone());
        save_board(&board_path(), &board).map_err(layout_error)?;

        let text_scale = text_scale_factor();
        let dark = effective_dark(&board.settings);
        let accent = system_accent_color();
        let transparency = transparency_enabled();
        let use_24h = system_uses_24h_clock();

        let taskbar_active = board.settings.taskbar_enabled;
        let native_bar_px = native_taskbar_offset_px(trial, &monitor);
        let eff_scale = (monitor.scale * board.settings.ui_scale).clamp(0.75, 4.5);
        let bottom_inset =
            compute_desktop_bottom_inset(taskbar_active, text_scale, native_bar_px, eff_scale);

        let scene = Scene::new(
            desktop,
            monitor,
            dark,
            &board,
            text_scale,
            bottom_inset,
            !taskbar_active,
            false,
        )?;
        let icons = IconStore::new(host);

        let (taskbar_pair, taskbar_ui, reserved_strip_px) = if taskbar_active {
            create_taskbar_stack(
                &scene.gfx(),
                &monitor,
                native_bar_px,
                board.settings.ui_scale,
                text_scale,
                dark,
                accent,
                transparency,
            )?
        } else {
            (None, None, 0)
        };

        let mut hotkey = HotkeyManager::new(host);
        let _ = hotkey.register(board.settings.hotkey);

        let tip = format!("SmoothDeck ({})", format_hotkey(board.settings.hotkey));
        let tray = TrayIcon::new(host, &tip);

        let mut tracker = WindowTracker::new();
        tracker.start_watching(host);

        let mut app = Self {
            trial,
            host,
            desktop,
            monitor,
            desktop_mode: DesktopMode::Desktop,
            text_scale,
            dark,
            accent,
            transparency,
            use_24h,
            scene,
            taskbar_pair,
            taskbar_ui,
            work_area_strip: None,
            reserved_strip_px,
            strip_updated_at: None,
            tracker,
            running_windows: Vec::new(),
            unpinned_order: Vec::new(),
            taskbar_entries: Vec::new(),
            tray,
            hotkey,
            icons,
            board,
            catalog,
            fullscreen_occluded: false,
            appbar_fullscreen: false,
            session_locked: false,
            zorder_followups_left: 0,
            current_page: 0,
            edit_mode: false,
            search_query: String::new(),
            search_focused: false,
            search_results: Vec::new(),
            open_folder: None,
            editing_folder_card: None,
            folder_editing_title: false,
            folder_title_draft: String::new(),
            drawer: None,
            drawer_scroll: 0.0,
            context_menu: None,
            context_target: None,
            pending_press: None,
            dragging: None,
            dim_dragging: false,
            last_cursor_dip: (0.0, 0.0),
            taskbar_hovered: None,
            pending_tb_tooltip: None,
            pending_tb_press: None,
            tb_pin_drag: None,
            last_tb_cursor_dip: (0.0, 0.0),
            dirty: true,
            taskbar_dirty: true,
            should_quit: false,
        };

        // Initial desktop & taskbar render before showing windows to avoid any uninitialized flash.
        app.refresh_windows();
        app.sync_scene();
        app.sync_taskbar();
        app.dirty = false;
        app.taskbar_dirty = false;

        // Show persistent Desktop window at the desktop layer and raise the Glass Taskbar.
        show_desktop_initial(app.desktop);
        if let Some(ref mut pair) = app.taskbar_pair {
            pair.set_visible(true);
            pair.raise_topmost();
        }

        // Hide native desktop icons & taskbar FIRST (queuing ABS_AUTOHIDE on the shell worker)
        // BEFORE registering our AppBar WorkAreaStrip so Explorer never stacks reservations.
        if !trial {
            shell_native::hide_native_shell(taskbar_active, true);
            if taskbar_active {
                if let Some(ref pair) = app.taskbar_pair {
                    let strip = WorkAreaStrip::new(pair.show_hwnd(), WM_APPBAR);
                    strip.set(&app.monitor, app.reserved_strip_px);
                    app.work_area_strip = Some(strip);
                    app.strip_updated_at = Some(Instant::now());
                }
            }
        }

        app.arm_clock_timer();
        set_timer(app.host, TIMER_SHELL_CHECK, SHELL_CHECK_MS);
        app.refresh_fullscreen_and_power();
        Ok(app)
    }

    pub fn run(&mut self) {
        let mut msg = MSG::default();
        while !self.should_quit {
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while let Some(ev) = next_event() {
                self.handle_event(ev);
                if self.should_quit {
                    break;
                }
            }
            if self.dirty {
                self.dirty = false;
                self.sync_scene();
            }
            if self.taskbar_dirty {
                self.taskbar_dirty = false;
                self.sync_taskbar();
            }
        }

        self.hotkey.unregister();
        for id in [
            TIMER_FRAME,
            TIMER_LONG_PRESS,
            TIMER_EDGE_FLIP,
            TIMER_ZORDER_GUARD,
            TIMER_SHELL_CHECK,
            TIMER_TASKBAR_CLOCK,
            TIMER_TASKBAR_TOOLTIP,
            TIMER_REHIDE_FOLLOWUP,
        ] {
            kill_timer(self.host, id);
        }
        // Release AppBar reservation before restoring Explorer's native shell.
        self.work_area_strip = None;
        if !self.trial {
            shell_native::restore_all_async(Duration::from_secs(2));
        }
    }

    fn motion(&self) -> Motion {
        self.board.settings.motion(reduced_motion())
    }

    fn save(&self) {
        // A single notification per failed-save streak avoids repeated dialogs
        // when an edit gesture produces multiple saves.
        use std::sync::atomic::{AtomicBool, Ordering};
        static WARNED: AtomicBool = AtomicBool::new(false);
        match save_board(&board_path(), &self.board) {
            Ok(()) => WARNED.store(false, Ordering::Relaxed),
            Err(error) if !WARNED.swap(true, Ordering::Relaxed) => {
                let _ = layout_error(error);
            }
            Err(_) => {}
        }
    }

    fn update_search(&mut self) {
        self.search_results = search_apps(&self.board, &self.catalog, &self.search_query, 24);
    }

    fn refresh_windows(&mut self) {
        self.running_windows = self.tracker.enumerate(self.monitor.id);
        let prev_entries = std::mem::take(&mut self.taskbar_entries);
        let merged = merge_taskbar_entries(
            &self.board.dock,
            &self.running_windows,
            &self.unpinned_order,
        );
        self.unpinned_order = merged
            .iter()
            .filter(|e| !e.is_pinned)
            .map(|e| e.key.clone())
            .collect();
        if merged != prev_entries {
            self.taskbar_dirty = true;
        }
        self.taskbar_entries = merged;
    }

    fn taskbar_render_state(&self) -> (TaskbarRenderState, u32) {
        let clk = read_local_clock(self.use_24h);
        let fg = win_tracker::foreground_hwnd();
        let desktop_focused = fg == self.desktop || self.desktop_mode == DesktopMode::Overlay;
        let st = TaskbarRenderState {
            date_short: clk.date_short,
            date_long: clk.date_long,
            time_str: clk.time_str,
            clock_template_date: clk.template_date,
            clock_template_time: clk.template_time,
            text_scale: self.text_scale,
            magnify: self.board.settings.taskbar_magnify,
            desktop_focused,
            edit_mode: self.edit_mode,
            bg_studio_open: matches!(self.drawer, Some(DrawerMode::BackgroundStudio)),
            settings_open: matches!(self.drawer, Some(DrawerMode::Settings)),
        };
        (st, clk.ms_until_next_minute)
    }

    fn arm_clock_timer(&self) {
        if self.taskbar_ui.is_some() {
            let clk = read_local_clock(self.use_24h);
            set_timer(self.host, TIMER_TASKBAR_CLOCK, clk.ms_until_next_minute);
        } else {
            kill_timer(self.host, TIMER_TASKBAR_CLOCK);
        }
    }

    fn sync_scene(&mut self) {
        if self.current_page >= self.board.pages.len() {
            self.current_page = self.board.pages.len().saturating_sub(1);
        }
        let dragging_id = self.dragging.as_ref().map(|d| d.item_id.clone());
        let motion = self.motion();
        self.scene.sync_all(
            &self.board,
            &mut self.icons,
            self.current_page,
            self.edit_mode,
            &self.search_query,
            self.search_focused,
            &self.search_results,
            self.open_folder,
            self.editing_folder_card,
            self.folder_editing_title,
            &self.folder_title_draft,
            self.drawer.as_ref(),
            self.drawer_scroll,
            &self.catalog,
            self.context_menu.as_ref(),
            dragging_id.as_deref(),
            motion,
        );
        self.update_frame_timer();
    }

    fn sync_taskbar(&mut self) {
        if self.taskbar_ui.is_none() {
            return;
        }
        let (st, _) = self.taskbar_render_state();
        let motion = self.motion();
        let (regions, scale) = {
            let ui = self.taskbar_ui.as_mut().unwrap();
            let regions = ui.sync(&self.taskbar_entries, &st, &mut self.icons, motion);
            (regions, ui.scale())
        };
        if let Some(ref mut pair) = self.taskbar_pair {
            pair.set_hit_regions_dip(&regions, scale);
        }
        self.update_frame_timer();
    }

    fn apply_taskbar_regions(&mut self, regions: &[(smooth_shapes::Rect, f32)]) {
        if let (Some(ref mut pair), Some(ref ui)) = (&mut self.taskbar_pair, &self.taskbar_ui) {
            pair.set_hit_regions_dip(regions, ui.scale());
        }
    }

    fn enter_overlay(&mut self, focus_search: bool) {
        if self.desktop_mode == DesktopMode::Overlay {
            if focus_search && !self.search_focused {
                self.search_focused = true;
                self.dirty = true;
            }
            return;
        }
        self.desktop_mode = DesktopMode::Overlay;
        self.scene.set_shell_state(
            self.scene.bottom_inset,
            self.scene.show_dock,
            true,
            &self.board,
        );
        if focus_search {
            self.search_focused = true;
        }
        set_desktop_mode(
            self.desktop,
            DesktopMode::Overlay,
            self.taskbar_pair.as_ref(),
        );
        self.sync_scene();
        self.dirty = false;
        self.scene.animate_open(self.motion());
        self.taskbar_dirty = true;
        self.update_frame_timer();
    }

    fn exit_overlay(&mut self) {
        if self.desktop_mode != DesktopMode::Overlay {
            return;
        }
        self.cancel_drag();
        self.context_menu = None;
        self.commit_active_title_edit();
        self.desktop_mode = DesktopMode::Desktop;
        self.scene.set_shell_state(
            self.scene.bottom_inset,
            self.scene.show_dock,
            false,
            &self.board,
        );
        set_desktop_mode(
            self.desktop,
            DesktopMode::Desktop,
            self.taskbar_pair.as_ref(),
        );
        self.schedule_zorder_guard();
        self.dirty = true;
        self.taskbar_dirty = true;
        self.scene.trim();
        self.update_frame_timer();
    }

    fn toggle_overlay(&mut self) {
        match self.desktop_mode {
            DesktopMode::Overlay => self.exit_overlay(),
            DesktopMode::Desktop => self.enter_overlay(false),
        }
    }

    fn schedule_zorder_guard(&mut self) {
        if self.desktop_mode == DesktopMode::Desktop {
            self.zorder_followups_left = 2;
            set_timer(self.host, TIMER_ZORDER_GUARD, 150);
        }
    }

    fn reveal_desktop_for_tool(&mut self) {
        // If another application is currently in the foreground above Desktop, promote to Overlay
        // so Edit Mode / Background Studio / Settings are immediately visible and interactive.
        let fg = win_tracker::foreground_hwnd();
        if self.desktop_mode == DesktopMode::Desktop && fg != 0 && !win_tracker::is_own_window(fg) {
            self.enter_overlay(false);
        }
    }

    fn restore_and_quit(&mut self) {
        self.work_area_strip = None;
        if !self.trial {
            shell_native::restore_all_async(Duration::from_secs(2));
        }
        self.should_quit = true;
    }

    /// UI timer runs ONLY while ephemeral bloom FX or pop-out glass ticks remain.
    /// Background shaders run on their own VSync-paced GPU thread!
    fn update_frame_timer(&self) {
        let tb_fx = self.taskbar_ui.as_ref().is_some_and(|u| u.has_pending_fx());
        if self.scene.has_pending_fx() || tb_fx {
            set_timer(self.host, TIMER_FRAME, 16);
        } else {
            kill_timer(self.host, TIMER_FRAME);
        }
    }

    fn refresh_fullscreen_and_power(&mut self) {
        let fg = win_tracker::foreground_hwnd();
        let fs = if self.desktop_mode == DesktopMode::Overlay {
            false
        } else {
            self.appbar_fullscreen || win_tracker::is_monitor_fullscreen(self.monitor.id, fg)
        };
        if fs != self.fullscreen_occluded {
            self.fullscreen_occluded = fs;
            let motion = self.motion();
            if let Some(ref mut ui) = self.taskbar_ui {
                ui.set_fullscreen_hidden(fs, motion);
                let regions = ui.current_input_regions();
                let scale = ui.scale();
                if let Some(ref mut pair) = self.taskbar_pair {
                    pair.set_hit_regions_dip(&regions, scale);
                }
            }
            self.update_frame_timer();
        }
        self.scene
            .set_background_paused(self.session_locked || self.fullscreen_occluded);
    }

    fn reconcile_taskbar_enabled(&mut self) {
        let want = self.board.settings.taskbar_enabled;
        let have = self.taskbar_ui.is_some();
        if want == have {
            return;
        }
        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);
        let eff_scale = (self.monitor.scale * self.board.settings.ui_scale).clamp(0.75, 4.5);

        if want {
            if let Ok((pair, ui, strip_px)) = create_taskbar_stack(
                &self.scene.gfx(),
                &self.monitor,
                native_bar_px,
                self.board.settings.ui_scale,
                self.text_scale,
                self.dark,
                self.accent,
                self.transparency,
            ) {
                self.taskbar_pair = pair;
                self.taskbar_ui = ui;
                self.reserved_strip_px = strip_px;
                if let Some(ref mut p) = self.taskbar_pair {
                    p.set_visible(true);
                    p.raise_topmost();
                }
                // Hide native taskbar FIRST (ABS_AUTOHIDE) before registering WorkAreaStrip.
                if !self.trial {
                    shell_native::hide_native_shell(true, true);
                    if let Some(ref p) = self.taskbar_pair {
                        let strip = WorkAreaStrip::new(p.show_hwnd(), WM_APPBAR);
                        strip.set(&self.monitor, strip_px);
                        self.work_area_strip = Some(strip);
                        self.strip_updated_at = Some(Instant::now());
                    }
                }
            }
        } else {
            kill_timer(self.host, TIMER_TASKBAR_CLOCK);
            kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
            self.work_area_strip = None;
            self.reserved_strip_px = 0;
            self.taskbar_ui = None;
            self.taskbar_pair = None;
            self.taskbar_hovered = None;
            self.pending_tb_tooltip = None;
            self.pending_tb_press = None;
            self.tb_pin_drag = None;
            if !self.trial {
                // Restore ONLY the native taskbar; keep desktop icons hidden and preserve journal.
                shell_native::restore_taskbar_only_async(Duration::from_secs(2));
            }
        }

        let active = self.taskbar_ui.is_some();
        let bottom_inset =
            compute_desktop_bottom_inset(active, self.text_scale, native_bar_px, eff_scale);
        self.scene.set_shell_state(
            bottom_inset,
            !active,
            self.desktop_mode == DesktopMode::Overlay,
            &self.board,
        );
        self.arm_clock_timer();
        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn rebuild_for_monitor(&mut self, next_monitor: MonitorInfo) {
        self.close_taskbar_popovers();
        self.monitor = next_monitor;
        move_desktop(self.desktop, &self.monitor);

        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);
        let eff_scale = (self.monitor.scale * self.board.settings.ui_scale).clamp(0.75, 4.5);
        let tb_active = self.taskbar_ui.is_some();
        let bottom_inset =
            compute_desktop_bottom_inset(tb_active, self.text_scale, native_bar_px, eff_scale);

        let _ = self.scene.recover_devices();
        self.scene.resize(
            self.monitor,
            &self.board,
            self.dark,
            self.text_scale,
            bottom_inset,
            !tb_active,
            self.desktop_mode == DesktopMode::Overlay,
        );

        let tb_mon = taskbar_monitor_info(&self.monitor, native_bar_px);
        if let Some(ref mut pair) = self.taskbar_pair {
            pair.reposition(&self.monitor, native_bar_px);
        }
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.resize(
                tb_mon,
                self.board.settings.ui_scale,
                self.text_scale,
                self.dark,
                self.accent,
                self.transparency,
            );
            let strip_px = (reserved_bottom_dip(self.text_scale) * ui.scale()).round() as i32;
            self.reserved_strip_px = strip_px;
            if let Some(ref strip) = self.work_area_strip {
                strip.set(&self.monitor, strip_px);
                self.strip_updated_at = Some(Instant::now());
            }
        }
        if self.desktop_mode == DesktopMode::Desktop {
            sync_desktop_zorder(self.desktop);
        }
        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn handle_settings_change(&mut self) {
        let next_ts = text_scale_factor();
        let next_dark = effective_dark(&self.board.settings);
        let next_accent = system_accent_color();
        let next_trans = transparency_enabled();
        let next_24h = system_uses_24h_clock();

        let ts_changed = (next_ts - self.text_scale).abs() > 0.005;
        let theme_changed =
            next_dark != self.dark || next_accent != self.accent || next_trans != self.transparency;
        let clock_changed = next_24h != self.use_24h;

        if !ts_changed && !theme_changed && !clock_changed {
            return;
        }

        if ts_changed || theme_changed {
            self.close_taskbar_popovers();
        }

        self.text_scale = next_ts;
        self.dark = next_dark;
        self.accent = next_accent;
        self.transparency = next_trans;
        self.use_24h = next_24h;

        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);
        let eff_scale = (self.monitor.scale * self.board.settings.ui_scale).clamp(0.75, 4.5);
        let tb_active = self.taskbar_ui.is_some();
        let bottom_inset =
            compute_desktop_bottom_inset(tb_active, self.text_scale, native_bar_px, eff_scale);

        if theme_changed {
            self.scene.refresh_palette(self.dark);
            self.scene.apply_background(
                &self.board.background,
                self.board.settings.bg_quality,
                self.dark,
            );
        }
        if ts_changed {
            self.scene.set_text_scale(self.text_scale, &self.board);
            self.scene.set_shell_state(
                bottom_inset,
                !tb_active,
                self.desktop_mode == DesktopMode::Overlay,
                &self.board,
            );
        }

        let tb_mon = taskbar_monitor_info(&self.monitor, native_bar_px);
        if let Some(ref mut ui) = self.taskbar_ui {
            if ts_changed {
                ui.resize(
                    tb_mon,
                    self.board.settings.ui_scale,
                    self.text_scale,
                    self.dark,
                    self.accent,
                    self.transparency,
                );
                let strip_px = (reserved_bottom_dip(self.text_scale) * ui.scale()).round() as i32;
                if strip_px != self.reserved_strip_px {
                    self.reserved_strip_px = strip_px;
                    if let Some(ref strip) = self.work_area_strip {
                        strip.set(&self.monitor, strip_px);
                        self.strip_updated_at = Some(Instant::now());
                    }
                }
            } else if theme_changed {
                ui.refresh_theme(self.dark, self.accent, self.transparency);
            }
        }

        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn handle_event(&mut self, ev: WinEvent) {
        match ev {
            WinEvent::Hotkey | WinEvent::ToggleRequest | WinEvent::TrayLeftClick => {
                self.toggle_overlay();
            }
            WinEvent::IpcQuit | WinEvent::Quit => self.should_quit = true,
            WinEvent::TrayRightClick => {
                self.tray
                    .show_menu(&self.board.background.active, startup_enabled());
            }
            WinEvent::MenuCommand(cmd) => self.handle_tray_cmd(cmd),
            WinEvent::IconsReady => {
                if self.icons.poll() {
                    self.dirty = true;
                    self.taskbar_dirty = true;
                }
            }
            WinEvent::TrackerWake => self.handle_tracker_events(),
            WinEvent::ShellHook(code, target_hwnd) => self.handle_shell_hook(code, target_hwnd),
            WinEvent::ExplorerRestarted => self.handle_explorer_restarted(),
            WinEvent::AppBarPosChanged => self.check_work_area_strip(),
            WinEvent::AppBarFullscreen(active) => {
                self.appbar_fullscreen = active;
                self.refresh_fullscreen_and_power();
            }
            WinEvent::SettingChanged => self.handle_settings_change(),
            WinEvent::SessionLocked(locked) => {
                self.session_locked = locked;
                if !locked && self.desktop_mode == DesktopMode::Desktop {
                    sync_desktop_zorder(self.desktop);
                    self.schedule_zorder_guard();
                }
                self.refresh_fullscreen_and_power();
            }
            WinEvent::Move(x, y) => self.on_move(x, y),
            WinEvent::Leave => {
                let m = self.motion();
                self.scene.set_hover(None, m);
            }
            WinEvent::Press(btn, x, y) => self.on_press(btn, x, y),
            WinEvent::Release(btn, x, y) => self.on_release(btn, x, y),
            WinEvent::Wheel(delta, horizontal) => self.on_wheel(delta, horizontal),
            WinEvent::KeyDown(vk) => self.on_key(vk),
            WinEvent::Char(ch) => self.on_char(ch),
            WinEvent::DropFiles(paths) => self.on_drop_files(paths),
            WinEvent::TaskbarMove(x, y) => self.on_taskbar_move(x, y),
            WinEvent::TaskbarLeave => self.on_taskbar_leave(),
            WinEvent::TaskbarPress(btn, x, y) => self.on_taskbar_press(btn, x, y),
            WinEvent::TaskbarRelease(btn, x, y) => self.on_taskbar_release(btn, x, y),
            WinEvent::TaskbarWheel(delta) => self.on_taskbar_wheel(delta),
            WinEvent::TaskbarDismissPopovers => self.close_taskbar_popovers(),
            WinEvent::TaskbarCaptureLost => self.on_taskbar_capture_lost(),
            WinEvent::Timer(id) => self.on_timer(id),
            WinEvent::DpiChanged | WinEvent::DisplayChanged => {
                let m = monitor_primary();
                let current = monitor_for_window(self.desktop);
                let target = if m.id != 0 { m } else { current };
                if target != self.monitor {
                    self.rebuild_for_monitor(target);
                }
            }
        }
    }

    fn handle_tracker_events(&mut self) {
        let events = self.tracker.poll_events();
        let mut need_list = false;
        let mut need_fg = false;
        let mut rehide_bar = false;
        let mut rehide_icons = false;

        for ev in events {
            match ev {
                TrackerEvent::WindowListChanged => need_list = true,
                TrackerEvent::ForegroundChanged(_) => {
                    need_list = true;
                    need_fg = true;
                }
                TrackerEvent::ExplorerTaskbarShown => rehide_bar = true,
                TrackerEvent::DesktopIconsShown => rehide_icons = true,
            }
        }

        if rehide_bar && !self.trial && self.taskbar_ui.is_some() {
            shell_native::rehide_taskbar();
            set_timer(self.host, TIMER_REHIDE_FOLLOWUP, 300);
        }
        if rehide_icons && !self.trial {
            shell_native::rehide_desktop_icons();
            set_timer(self.host, TIMER_REHIDE_FOLLOWUP, 300);
        }
        if need_fg {
            // Dismiss taskbar popovers when another window steals foreground.
            let fg = win_tracker::foreground_hwnd();
            if fg != 0 && !win_tracker::is_own_window(fg) {
                self.close_taskbar_popovers();
            }
            if self.desktop_mode == DesktopMode::Desktop {
                sync_desktop_zorder(self.desktop);
                self.schedule_zorder_guard();
            }
            self.taskbar_dirty = true;
        }
        if need_list {
            self.refresh_windows();
            if self.desktop_mode == DesktopMode::Desktop {
                sync_desktop_zorder(self.desktop);
            }
            self.refresh_fullscreen_and_power();
        }
    }

    fn handle_shell_hook(&mut self, code: u32, target_hwnd: isize) {
        match code {
            HSHELL_FLASH => {
                if target_hwnd != 0 {
                    self.tracker.mark_flashing(target_hwnd, true);
                    self.refresh_windows();
                }
            }
            HSHELL_WINDOWCREATED
            | HSHELL_WINDOWDESTROYED
            | HSHELL_WINDOWACTIVATED
            | HSHELL_RUDEAPPACTIVATED
            | HSHELL_REDRAW => {
                self.refresh_windows();
                if self.desktop_mode == DesktopMode::Desktop
                    && matches!(
                        code,
                        HSHELL_WINDOWACTIVATED | HSHELL_RUDEAPPACTIVATED | HSHELL_WINDOWCREATED
                    )
                {
                    sync_desktop_zorder(self.desktop);
                }
                self.refresh_fullscreen_and_power();
            }
            _ => {}
        }
    }

    fn handle_explorer_restarted(&mut self) {
        let tb_active = self.taskbar_ui.is_some();
        if !self.trial {
            shell_native::rehide_after_explorer_restart(tb_active, true);
            set_timer(self.host, TIMER_REHIDE_FOLLOWUP, 1200);
        }
        // Recreate AppBar registration since Explorer dropped all old registrations.
        if tb_active && !self.trial {
            self.work_area_strip = None;
            if let (Some(ref pair), Some(ref ui)) = (&self.taskbar_pair, &self.taskbar_ui) {
                let strip = WorkAreaStrip::new(pair.show_hwnd(), WM_APPBAR);
                let px_h = (reserved_bottom_dip(self.text_scale) * ui.scale()).round() as i32;
                strip.set(&self.monitor, px_h);
                self.reserved_strip_px = px_h;
                self.work_area_strip = Some(strip);
                self.strip_updated_at = Some(Instant::now());
            }
        }
        self.tray.re_add();
        if self.desktop_mode == DesktopMode::Desktop {
            sync_desktop_zorder(self.desktop);
            self.schedule_zorder_guard();
        }
    }

    fn check_work_area_strip(&mut self) {
        if self.trial || self.reserved_strip_px <= 0 {
            return;
        }
        if self
            .strip_updated_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        if let Some(ref strip) = self.work_area_strip {
            if strip.is_uncovered(&self.monitor, self.reserved_strip_px) {
                strip.set(&self.monitor, self.reserved_strip_px);
                self.strip_updated_at = Some(Instant::now());
            }
        }
    }

    fn close_taskbar_popovers(&mut self) {
        let motion = self.motion();
        let mut updated: Option<Vec<(smooth_shapes::Rect, f32)>> = None;
        if let Some(ref mut ui) = self.taskbar_ui {
            if ui.menu_open() {
                updated = Some(ui.close_menu(motion));
            }
            if ui.overflow_open() {
                updated = Some(ui.close_overflow(motion));
            }
            if ui.tooltip_visible() {
                ui.hide_tooltip(motion);
            }
        }
        if let Some(regions) = updated {
            self.apply_taskbar_regions(&regions);
            self.update_frame_timer();
        }
    }

    fn handle_tray_cmd(&mut self, cmd: usize) {
        match cmd {
            CMD_TOGGLE => self.toggle_overlay(),
            CMD_EDIT => {
                self.edit_mode = true;
                self.reveal_desktop_for_tool();
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            CMD_RESCAN => {
                self.catalog = discover_installed_apps();
                self.update_search();
                self.dirty = true;
            }
            CMD_STARTUP => {
                let next = !startup_enabled();
                set_startup(next);
                self.board.settings.launch_at_startup = next;
                self.save();
                self.dirty = true;
            }
            CMD_SETTINGS => {
                self.open_drawer(DrawerMode::Settings);
                self.reveal_desktop_for_tool();
            }
            CMD_BG_GLASS => self.set_background(BackgroundKind::FrostedGlass),
            CMD_BG_LIVE => self.set_background(BackgroundKind::LiveDesktopBlur),
            CMD_BG_AURORA => {
                self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk))
            }
            CMD_BG_NEBULA => {
                self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::LiquidNebula))
            }
            CMD_BG_CYBER => {
                self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CyberGrid3D))
            }
            CMD_BG_CRYSTAL => {
                self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CrystalWarp3D))
            }
            CMD_BG_STUDIO => {
                self.open_drawer(DrawerMode::BackgroundStudio);
                self.reveal_desktop_for_tool();
            }
            CMD_RESTORE_SHELL => self.restore_and_quit(),
            CMD_QUIT => self.should_quit = true,
            _ => {}
        }
    }

    fn open_drawer(&mut self, mode: DrawerMode) {
        self.drawer = Some(mode);
        self.drawer_scroll = 0.0;
        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn set_background(&mut self, kind: BackgroundKind) {
        self.board.background.active = kind;
        self.save();
        self.scene.apply_background(
            &self.board.background,
            self.board.settings.bg_quality,
            self.dark,
        );
        self.dirty = true;
    }

    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scene.scale, y as f32 / self.scene.scale)
    }

    fn taskbar_dip(&self, x: i32, y: i32) -> (f32, f32) {
        let k = self
            .taskbar_ui
            .as_ref()
            .map_or(self.scene.scale, TaskbarUi::scale);
        (x as f32 / k, y as f32 / k)
    }

    // -------------------------------------------------------------------------
    // Taskbar pointer & command handling
    // -------------------------------------------------------------------------

    fn on_taskbar_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.taskbar_dip(x, y);
        self.last_tb_cursor_dip = (dx, dy);
        let motion = self.motion();

        // Upgrade pending pinned-icon press to drag once pointer moves > 6 DIPs.
        if self.tb_pin_drag.is_none() {
            let start_drag = self.pending_tb_press.as_ref().and_then(|p| {
                let pin_idx = p.pin_index?;
                let key = p.entry_key.as_ref()?;
                if (dx - p.start_dip.0).hypot(dy - p.start_dip.1) <= 6.0 {
                    return None;
                }
                Some((pin_idx, key.clone()))
            });
            if let Some((pin_idx, key)) = start_drag {
                if let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == key).cloned() {
                    if let Some(ref mut ui) = self.taskbar_ui {
                        ui.begin_pin_drag(&entry, &mut self.icons, (dx, dy), motion);
                    }
                    self.tb_pin_drag = Some(TaskbarPinDrag {
                        from_pin_idx: pin_idx,
                        target_pin_idx: pin_idx,
                        last_x: dx,
                        last_time: Instant::now(),
                    });
                    kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
                    self.pending_tb_tooltip = None;
                    self.taskbar_dirty = true;
                }
            }
        }

        if let Some(ref mut drag) = self.tb_pin_drag {
            let now = Instant::now();
            let dt = now
                .saturating_duration_since(drag.last_time)
                .as_secs_f32()
                .max(0.004);
            let vx = (dx - drag.last_x) / dt;
            drag.last_x = dx;
            drag.last_time = now;
            if let Some(ref mut ui) = self.taskbar_ui {
                if let Some(slot_idx) =
                    ui.update_pin_drag((dx, dy), vx, self.board.dock.len(), motion)
                {
                    drag.target_pin_idx = slot_idx;
                }
            }
            return;
        }

        let hit = self
            .taskbar_ui
            .as_mut()
            .and_then(|ui| ui.on_pointer_move(dx, dy, &self.taskbar_entries, motion));

        if hit != self.taskbar_hovered {
            self.taskbar_hovered = hit.clone();
            let tooltip_worthy = hit.as_ref().is_some_and(|h| {
                matches!(
                    h,
                    TaskbarHit::HomeButton
                        | TaskbarHit::AppSlot { .. }
                        | TaskbarHit::OverflowButton { .. }
                        | TaskbarHit::SystemBtn(_)
                )
            });

            if tooltip_worthy {
                let already_shown = self
                    .taskbar_ui
                    .as_ref()
                    .is_some_and(TaskbarUi::tooltip_visible);
                let target = hit.unwrap();
                if already_shown {
                    kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
                    self.pending_tb_tooltip = None;
                    let clk = read_local_clock(self.use_24h);
                    if let Some(ref mut ui) = self.taskbar_ui {
                        ui.show_tooltip(&target, &self.taskbar_entries, &clk.date_long, motion);
                    }
                } else {
                    self.pending_tb_tooltip = Some(target);
                    set_timer(self.host, TIMER_TASKBAR_TOOLTIP, TOOLTIP_DWELL_MS);
                }
            } else {
                kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
                self.pending_tb_tooltip = None;
                if let Some(ref mut ui) = self.taskbar_ui {
                    ui.hide_tooltip(motion);
                }
            }
        }
        self.update_frame_timer();
    }

    fn on_taskbar_leave(&mut self) {
        kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
        self.pending_tb_tooltip = None;
        self.taskbar_hovered = None;
        let motion = self.motion();
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.on_pointer_leave(motion);
        }
        self.update_frame_timer();
    }

    fn on_taskbar_capture_lost(&mut self) {
        let motion = self.motion();
        self.pending_tb_press = None;
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.set_pressed(None, motion);
        }
        if self.tb_pin_drag.take().is_some() {
            if let Some(ref mut ui) = self.taskbar_ui {
                ui.end_pin_drag(motion);
            }
            self.taskbar_dirty = true;
        }
        self.update_frame_timer();
    }

    fn on_taskbar_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
        let (dx, dy) = self.taskbar_dip(x, y);
        self.last_tb_cursor_dip = (dx, dy);
        let motion = self.motion();

        kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
        self.pending_tb_tooltip = None;
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.hide_tooltip(motion);
        }

        // Handle open context menu first.
        if self.taskbar_ui.as_ref().is_some_and(TaskbarUi::menu_open) {
            let cmd = self
                .taskbar_ui
                .as_ref()
                .and_then(|ui| ui.hit_menu((dx, dy)));
            let regions = self
                .taskbar_ui
                .as_mut()
                .map(|ui| ui.close_menu(motion))
                .unwrap_or_default();
            self.apply_taskbar_regions(&regions);
            if let Some(c) = cmd {
                self.execute_taskbar_menu_cmd(c);
                return;
            }
            if btn == MouseBtn::Left {
                return;
            }
        }

        // Handle open overflow popup next.
        if self
            .taskbar_ui
            .as_ref()
            .is_some_and(TaskbarUi::overflow_open)
        {
            let key = self
                .taskbar_ui
                .as_ref()
                .and_then(|ui| ui.hit_overflow((dx, dy)));
            if let Some(k) = key {
                let regions = self
                    .taskbar_ui
                    .as_mut()
                    .map(|ui| ui.close_overflow(motion))
                    .unwrap_or_default();
                self.apply_taskbar_regions(&regions);
                if btn == MouseBtn::Right {
                    if let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == k).cloned() {
                        let items = build_item_context_menu(&entry);
                        if let Some(ref mut ui) = self.taskbar_ui {
                            let r = ui.open_menu(dx, items, motion);
                            self.apply_taskbar_regions(&r);
                        }
                        if let Some(ref pair) = self.taskbar_pair {
                            pair.activate_for_popup();
                        }
                    }
                } else {
                    self.activate_or_launch_taskbar_entry(&k, btn == MouseBtn::Middle);
                }
                return;
            }
            let regions = self
                .taskbar_ui
                .as_mut()
                .map(|ui| ui.close_overflow(motion))
                .unwrap_or_default();
            self.apply_taskbar_regions(&regions);
            if btn == MouseBtn::Left {
                return;
            }
        }

        let hit = self.taskbar_ui.as_ref().and_then(|ui| {
            deck_core::taskbar::hit_test_taskbar(ui.layout(), &self.taskbar_entries, (dx, dy))
        });

        if btn == MouseBtn::Right {
            let (anchor_x, items) = match &hit {
                Some(TaskbarHit::AppSlot { index, key }) => {
                    let ax = self
                        .taskbar_ui
                        .as_ref()
                        .and_then(|ui| ui.layout().app_slots.get(*index))
                        .map_or(dx, |r| r.cx());
                    let menu = self
                        .taskbar_entries
                        .iter()
                        .find(|e| &e.key == key)
                        .map(build_item_context_menu)
                        .unwrap_or_else(|| build_chrome_context_menu(self.edit_mode));
                    (ax, menu)
                }
                _ => (dx, build_chrome_context_menu(self.edit_mode)),
            };
            let opened = if let Some(ref mut ui) = self.taskbar_ui {
                let regions = ui.open_menu(anchor_x, items, motion);
                let is_open = ui.menu_open();
                self.apply_taskbar_regions(&regions);
                is_open
            } else {
                false
            };
            if opened {
                if let Some(ref pair) = self.taskbar_pair {
                    pair.activate_for_popup();
                }
            }
            self.update_frame_timer();
            return;
        }

        if btn == MouseBtn::Middle {
            match hit {
                Some(TaskbarHit::HomeButton) => {
                    if let Some(ref ui) = self.taskbar_ui {
                        ui.trigger_home_hop(motion);
                    }
                    self.enter_overlay(true);
                }
                Some(TaskbarHit::AppSlot { key, .. }) => {
                    self.activate_or_launch_taskbar_entry(&key, true);
                }
                _ => {}
            }
            return;
        }

        if btn != MouseBtn::Left {
            return;
        }

        let Some(hit) = hit else {
            return;
        };

        let is_main = matches!(
            hit,
            TaskbarHit::HomeButton
                | TaskbarHit::AppSlot { .. }
                | TaskbarHit::OverflowButton { .. }
                | TaskbarHit::MainIslandChrome
        );
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.set_pressed(Some(&hit), motion);
            ui.spawn_bloom(is_main, (dx, dy), motion);
        }
        let (pin_index, entry_key) = match &hit {
            TaskbarHit::AppSlot { key, .. } => {
                let pin_idx = self
                    .taskbar_entries
                    .iter()
                    .find(|e| &e.key == key)
                    .and_then(|e| e.pin_index);
                (pin_idx, Some(key.clone()))
            }
            _ => (None, None),
        };
        self.pending_tb_press = Some(PendingTaskbarPress {
            hit,
            start_dip: (dx, dy),
            pin_index,
            entry_key,
        });
        self.update_frame_timer();
    }

    fn on_taskbar_release(&mut self, btn: MouseBtn, _x: i32, _y: i32) {
        if btn != MouseBtn::Left {
            return;
        }
        let motion = self.motion();
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.set_pressed(None, motion);
        }

        if let Some(drag) = self.tb_pin_drag.take() {
            if let Some(ref mut ui) = self.taskbar_ui {
                ui.end_pin_drag(motion);
            }
            self.pending_tb_press = None;
            self.taskbar_dirty = true;
            if drag.from_pin_idx != drag.target_pin_idx
                && reorder_dock_pin(&mut self.board, drag.from_pin_idx, drag.target_pin_idx)
            {
                self.save();
                self.refresh_windows();
                self.dirty = true;
            }
            self.update_frame_timer();
            return;
        }

        let Some(press) = self.pending_tb_press.take() else {
            return;
        };

        match press.hit {
            TaskbarHit::HomeButton => {
                if let Some(ref ui) = self.taskbar_ui {
                    ui.trigger_home_hop(motion);
                }
                let ctrl_held = unsafe { GetKeyState(VK_CONTROL_CODE) < 0 };
                if ctrl_held {
                    self.enter_overlay(true);
                } else if self.desktop_mode == DesktopMode::Overlay {
                    self.exit_overlay();
                } else {
                    let _ = shell_native::toggle_show_desktop();
                    sync_desktop_zorder(self.desktop);
                    self.schedule_zorder_guard();
                    self.taskbar_dirty = true;
                }
            }
            TaskbarHit::AppSlot { key, .. } => {
                self.activate_or_launch_taskbar_entry(&key, false);
            }
            TaskbarHit::OverflowButton { .. } => {
                let opened = if let Some(ref mut ui) = self.taskbar_ui {
                    let regions =
                        ui.toggle_overflow(&self.taskbar_entries, &mut self.icons, motion);
                    let is_open = ui.overflow_open();
                    self.apply_taskbar_regions(&regions);
                    is_open
                } else {
                    false
                };
                if opened {
                    if let Some(ref pair) = self.taskbar_pair {
                        pair.activate_for_popup();
                    }
                }
            }
            TaskbarHit::SystemBtn(sb) => self.execute_system_button(sb),
            TaskbarHit::MainIslandChrome | TaskbarHit::RightIslandChrome => {}
        }
        self.update_frame_timer();
    }

    fn on_taskbar_wheel(&mut self, delta: i32) {
        // Scroll cycles desktop pages when wheeling over the taskbar.
        if delta < 0 && self.current_page + 1 < self.board.pages.len() {
            self.current_page += 1;
            self.dirty = true;
        } else if delta > 0 && self.current_page > 0 {
            self.current_page -= 1;
            self.dirty = true;
        }
    }

    fn execute_system_button(&mut self, btn: SystemButton) {
        match btn {
            SystemButton::EditDesktop => {
                self.edit_mode = !self.edit_mode;
                self.commit_active_title_edit();
                if self.edit_mode {
                    self.reveal_desktop_for_tool();
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            SystemButton::BackgroundStudio => {
                if matches!(self.drawer, Some(DrawerMode::BackgroundStudio)) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::BackgroundStudio);
                    self.reveal_desktop_for_tool();
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            SystemButton::Settings => {
                if matches!(self.drawer, Some(DrawerMode::Settings)) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::Settings);
                    self.reveal_desktop_for_tool();
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            SystemButton::Clock => {
                let clk = read_local_clock(self.use_24h);
                let motion = self.motion();
                if let Some(ref mut ui) = self.taskbar_ui {
                    ui.show_tooltip(
                        &TaskbarHit::SystemBtn(SystemButton::Clock),
                        &self.taskbar_entries,
                        &clk.date_long,
                        motion,
                    );
                }
            }
            SystemButton::ShowDesktop => {
                if self.desktop_mode == DesktopMode::Overlay {
                    self.exit_overlay();
                }
                let _ = shell_native::toggle_show_desktop();
                sync_desktop_zorder(self.desktop);
                self.schedule_zorder_guard();
            }
        }
    }

    fn activate_or_launch_taskbar_entry(&mut self, key: &str, force_new_instance: bool) {
        let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == key).cloned() else {
            return;
        };
        let motion = self.motion();

        if force_new_instance || entry.windows.is_empty() {
            if let Some(ref ui) = self.taskbar_ui {
                ui.trigger_hop(key, motion);
            }
            launch_target(&entry.target, false);
            if self.desktop_mode == DesktopMode::Overlay && self.board.settings.close_on_launch {
                self.exit_overlay();
            }
            return;
        }

        if self.desktop_mode == DesktopMode::Overlay {
            self.exit_overlay();
        }

        if entry.is_active {
            if entry.windows.len() > 1 {
                if let Some(ref ui) = self.taskbar_ui {
                    ui.trigger_hop(key, motion);
                }
                win_tracker::activate_window(entry.windows[1].hwnd);
            } else {
                if let Some(ref ui) = self.taskbar_ui {
                    ui.trigger_dip(key, motion);
                }
                win_tracker::minimize_window(entry.windows[0].hwnd);
            }
        } else {
            if let Some(ref ui) = self.taskbar_ui {
                ui.trigger_hop(key, motion);
            }
            win_tracker::activate_window(entry.windows[0].hwnd);
        }
    }

    fn execute_taskbar_menu_cmd(&mut self, cmd: TaskbarMenuCmd) {
        match cmd {
            TaskbarMenuCmd::FocusWindow(h) => {
                if self.desktop_mode == DesktopMode::Overlay {
                    self.exit_overlay();
                }
                win_tracker::activate_window(h);
            }
            TaskbarMenuCmd::MinimizeWindow(h) => win_tracker::minimize_window(h),
            TaskbarMenuCmd::LaunchNewInstance(key) => {
                self.activate_or_launch_taskbar_entry(&key, true);
            }
            TaskbarMenuCmd::LaunchAsAdmin(key) => {
                if let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == key).cloned() {
                    launch_target(&entry.target, true);
                }
            }
            TaskbarMenuCmd::PinToTaskbar(key) => {
                if let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == key).cloned() {
                    let item = AppItem {
                        id: make_id("pin", &entry.target.dedup_key()),
                        name: entry.name,
                        target: entry.target,
                        icon_path: entry.icon_path,
                        accent_hex: None,
                    };
                    if pin_app_to_dock(&mut self.board, item) {
                        self.save();
                        self.refresh_windows();
                        self.dirty = true;
                        self.taskbar_dirty = true;
                    }
                }
            }
            TaskbarMenuCmd::UnpinFromTaskbar(key) => {
                if unpin_from_dock_by_key(&mut self.board, &key) {
                    self.save();
                    self.refresh_windows();
                    self.dirty = true;
                    self.taskbar_dirty = true;
                }
            }
            TaskbarMenuCmd::CloseWindow(h) => win_tracker::close_window(h),
            TaskbarMenuCmd::CloseAllWindows(key) => {
                if let Some(entry) = self.taskbar_entries.iter().find(|e| e.key == key).cloned() {
                    for w in entry.windows {
                        win_tracker::close_window(w.hwnd);
                    }
                }
            }
            TaskbarMenuCmd::ToggleEditDesktop => {
                self.execute_system_button(SystemButton::EditDesktop);
            }
            TaskbarMenuCmd::OpenBackgroundStudio => {
                self.open_drawer(DrawerMode::BackgroundStudio);
                self.reveal_desktop_for_tool();
            }
            TaskbarMenuCmd::OpenSettings => {
                self.open_drawer(DrawerMode::Settings);
                self.reveal_desktop_for_tool();
            }
            TaskbarMenuCmd::ToggleShowDesktop => {
                self.execute_system_button(SystemButton::ShowDesktop);
            }
            TaskbarMenuCmd::RestoreNativeShell => self.restore_and_quit(),
            TaskbarMenuCmd::ExitSmoothDeck => self.should_quit = true,
        }
    }

    // -------------------------------------------------------------------------
    // Desktop pointer, keyboard, drag-and-drop & actions
    // -------------------------------------------------------------------------

    fn on_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        self.last_cursor_dip = (dx, dy);
        let (dw, dh) = self.monitor.dip_size_with_ui(self.board.settings.ui_scale);
        let mx = (dx / dw).clamp(0.0, 1.0);
        let my = (dy / dh).clamp(0.0, 1.0);
        // Lock-free atomic parallax update — zero D2D repaint on mouse move!
        self.scene.bg.set_mouse_norm(mx, my);

        if self.dim_dragging {
            if let Some(sr) = self.scene.dim_slider_rect {
                let frac = ((dx - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0);
                let next = frac * 0.78;
                if (next - self.board.background.dim_opacity).abs() > 0.008 {
                    self.board.background.dim_opacity = next;
                    self.scene.bg.set_dim(next);
                    self.dirty = true;
                }
            }
            return;
        }

        // Upgrade pending press to drag when cursor moves > 6 DIPs
        if self.dragging.is_none() {
            let start_drag = self.pending_press.as_ref().and_then(|p| {
                if (dx - p.start_dip.0).hypot(dy - p.start_dip.1) <= 6.0 {
                    return None;
                }
                match p.kind {
                    PressKind::Item {
                        loc,
                        on_delete_badge: false,
                        ..
                    } => Some(loc),
                    PressKind::FolderHeader {
                        page,
                        slot,
                        on_delete: false,
                        on_resize: false,
                    } => Some(ItemLocation::PageSlot { page, slot }),
                    _ => None,
                }
            });
            if let Some(loc) = start_drag {
                self.begin_drag(loc, (dx, dy));
            }
        }

        let m = self.motion();
        if let Some(ref mut d) = self.dragging {
            let now = Instant::now();
            let dt = now
                .saturating_duration_since(d.last_time)
                .as_secs_f32()
                .max(0.004);
            let vx = (dx - d.last_x) / dt;
            d.last_x = dx;
            d.last_time = now;

            self.scene.move_drag_visual((dx, dy), vx, m);

            let intent = resolve_drag_intent(
                &self.scene.layout,
                &self.board,
                d.is_folder,
                Some(d.from),
                self.open_folder,
                self.current_page,
                (dx, dy),
            );
            match intent {
                DragIntent::EdgePageFlip { dir } => {
                    if d.edge_dir != dir {
                        d.edge_dir = dir;
                        set_timer(self.host, TIMER_EDGE_FLIP, 520);
                    }
                    self.scene.set_merge_target(None, m);
                }
                DragIntent::MergeIntoSlot { page, slot }
                | DragIntent::InsertIntoFolder { page, slot } => {
                    d.edge_dir = 0;
                    kill_timer(self.host, TIMER_EDGE_FLIP);
                    let target_id = self
                        .board
                        .pages
                        .get(page)
                        .and_then(|p| p.slots.get(slot))
                        .map(|s| s.id().to_string())
                        .filter(|id| id != &d.item_id);
                    self.scene.set_merge_target(target_id, m);
                }
                _ => {
                    d.edge_dir = 0;
                    kill_timer(self.host, TIMER_EDGE_FLIP);
                    self.scene.set_merge_target(None, m);
                }
            }
            return;
        }

        // Update hover scale feedback (pure compositor animation on icon_holder!)
        let hover_id = match self.hit_test_board((dx, dy)) {
            Some(HitTarget::Item { item_id, .. }) => Some(item_id),
            _ => None,
        };
        self.scene.set_hover(hover_id, m);
    }

    fn on_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
        self.close_taskbar_popovers();

        let (dx, dy) = self.dip(x, y);
        self.last_cursor_dip = (dx, dy);
        let motion = self.motion();

        // Context menu takes priority
        if self.context_menu.is_some() {
            if let Some(action) = self.hit_ui_action((dx, dy)) {
                if matches!(action, HitAction::ContextAction(_)) {
                    self.execute_action(action);
                    return;
                }
            }
            self.context_menu = None;
            self.context_target = None;
            self.dirty = true;
            if btn == MouseBtn::Left {
                return;
            }
        }

        if btn == MouseBtn::Right {
            match self.hit_test_board((dx, dy)) {
                Some(HitTarget::Item { loc, .. }) => self.open_item_context_menu(loc, (dx, dy)),
                Some(HitTarget::FolderHeader { page, slot, .. })
                | Some(HitTarget::FolderEmpty { page, slot })
                | Some(HitTarget::FolderOverflow { page, slot }) => {
                    self.open_item_context_menu(ItemLocation::PageSlot { page, slot }, (dx, dy));
                }
                None => {
                    self.context_target = None;
                    self.context_menu = Some(ContextMenuState {
                        origin_dip: (dx, dy),
                        items: vec![
                            ("New Folder Card".into(), ContextCmd::NewFolderCard, false),
                            (
                                "Smart Group into Folders".into(),
                                ContextCmd::SmartGroupFolders,
                                false,
                            ),
                            (
                                if self.edit_mode {
                                    "Exit Edit Mode".into()
                                } else {
                                    "Edit Layout".into()
                                },
                                ContextCmd::ToggleEditMode,
                                false,
                            ),
                            ("New Page".into(), ContextCmd::NewPage, false),
                            (
                                "Background Studio...".into(),
                                ContextCmd::OpenBgStudio,
                                false,
                            ),
                            (
                                "Rescan Installed Apps".into(),
                                ContextCmd::RescanApps,
                                false,
                            ),
                            ("Settings...".into(), ContextCmd::OpenSettings, false),
                        ],
                    });
                    self.dirty = true;
                }
            }
            return;
        }

        if btn != MouseBtn::Left {
            return;
        }

        // Dim scrim slider
        if let Some(sr) = self.scene.dim_slider_rect {
            if sr.inset(-4.0, -6.0).contains(dx, dy) {
                self.dim_dragging = true;
                let frac = ((dx - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0);
                self.board.background.dim_opacity = frac * 0.78;
                self.scene.bg.set_dim(self.board.background.dim_opacity);
                self.dirty = true;
                return;
            }
        }

        // Topmost UI hit zones (chrome, dots, folder modal title, drawer controls, menu)
        if let Some(action) = self.hit_ui_action((dx, dy)) {
            self.scene.spawn_bloom(
                rect(dx - 28.0, dy - 28.0, 56.0, 56.0),
                28.0,
                (dx, dy),
                motion,
            );
            self.update_frame_timer();
            self.execute_action(action);
            return;
        }

        // Inside drawer background swallows clicks
        if self.drawer.is_some() && self.scene.layout.drawer_rect.contains(dx, dy) {
            return;
        }

        // Clicking outside open folder modal closes it
        if let Some((fp, fs)) = self.open_folder {
            let count = get_folder(&self.board, fp, fs).map_or(0, |f| f.items.len());
            let modal = self.scene.layout.folder_modal_rect(count);
            if !modal.contains(dx, dy) {
                self.commit_active_title_edit();
                self.open_folder = None;
                self.dirty = true;
                return;
            }
        }

        // Search results grid hit
        if !self.search_query.trim().is_empty() {
            for (i, _) in self.search_results.iter().take(24).enumerate() {
                if self.scene.layout.search_tile_rect(i).contains(dx, dy) {
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::SearchItem { idx: i },
                        start_dip: (dx, dy),
                    });
                    return;
                }
            }
            return;
        }

        // Commit inline card title edit if user clicked outside
        if self.editing_folder_card.is_some() {
            self.commit_active_title_edit();
            self.dirty = true;
        }

        // Board / Dock / Folder Card hit testing
        if let Some(target) = self.hit_test_board((dx, dy)) {
            match target {
                HitTarget::Item {
                    loc,
                    item_id,
                    on_delete_badge,
                } => {
                    self.scene.set_pressed(&item_id, true, motion);
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::Item {
                            loc,
                            item_id,
                            on_delete_badge,
                        },
                        start_dip: (dx, dy),
                    });
                    if !self.edit_mode && !on_delete_badge {
                        set_timer(self.host, TIMER_LONG_PRESS, 450);
                    }
                }
                HitTarget::FolderHeader {
                    page,
                    slot,
                    on_delete,
                    on_resize,
                } => {
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::FolderHeader {
                            page,
                            slot,
                            on_delete,
                            on_resize,
                        },
                        start_dip: (dx, dy),
                    });
                }
                HitTarget::FolderOverflow { page, slot } => {
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::FolderOverflow { page, slot },
                        start_dip: (dx, dy),
                    });
                }
                HitTarget::FolderEmpty { page, slot } => {
                    if self.edit_mode {
                        self.pending_press = Some(PendingPress {
                            kind: PressKind::FolderHeader {
                                page,
                                slot,
                                on_delete: false,
                                on_resize: false,
                            },
                            start_dip: (dx, dy),
                        });
                    }
                }
            }
            return;
        }

        // Clicking empty desktop space dismisses an open drawer (never hides the Desktop!).
        if self.drawer.is_some() {
            self.drawer = None;
            self.dirty = true;
            self.taskbar_dirty = true;
        }
    }

    fn on_release(&mut self, btn: MouseBtn, x: i32, y: i32) {
        if btn != MouseBtn::Left {
            return;
        }
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);

        if self.dim_dragging {
            self.dim_dragging = false;
            self.save();
            return;
        }

        let (dx, dy) = self.dip(x, y);
        let motion = self.motion();

        if let Some(drag) = self.dragging.take() {
            self.scene.stop_drag_visual(motion);
            self.scene.set_merge_target(None, motion);
            let intent = resolve_drag_intent(
                &self.scene.layout,
                &self.board,
                drag.is_folder,
                Some(drag.from),
                self.open_folder,
                self.current_page,
                (dx, dy),
            );
            self.commit_drag(drag, intent);
            self.pending_press = None;
            return;
        }

        let Some(p) = self.pending_press.take() else {
            return;
        };

        match p.kind {
            PressKind::SearchItem { idx } => {
                if let Some(res) = self.search_results.get(idx).cloned() {
                    self.launch_and_maybe_demote(&res.item);
                }
            }
            PressKind::FolderOverflow { page, slot } => {
                self.open_folder = Some((page, slot));
                self.folder_editing_title = false;
                self.dirty = true;
            }
            PressKind::FolderHeader {
                page,
                slot,
                on_delete,
                on_resize,
            } => {
                if self.edit_mode && on_delete {
                    remove_item(&mut self.board, ItemLocation::PageSlot { page, slot });
                    self.save();
                    self.dirty = true;
                } else if self.edit_mode && on_resize {
                    if cycle_folder_size(&mut self.board, page, slot) {
                        self.save();
                        self.dirty = true;
                    }
                } else if self.edit_mode {
                    if let Some(f) = get_folder(&self.board, page, slot) {
                        self.editing_folder_card = Some((page, slot));
                        self.folder_title_draft = f.name.clone();
                        self.dirty = true;
                    }
                } else {
                    self.open_folder = Some((page, slot));
                    self.folder_editing_title = false;
                    self.dirty = true;
                }
            }
            PressKind::Item {
                loc,
                item_id,
                on_delete_badge,
            } => {
                self.scene.set_pressed(&item_id, false, motion);
                if self.edit_mode && on_delete_badge {
                    self.scene.trigger_dip(&item_id, motion);
                    remove_item(&mut self.board, loc);
                    if let Some((fp, fs)) = self.open_folder {
                        if get_folder(&self.board, fp, fs).is_none() {
                            self.open_folder = None;
                        }
                    }
                    self.save();
                    self.refresh_windows();
                    self.dirty = true;
                    self.taskbar_dirty = true;
                    return;
                }
                if self.edit_mode {
                    return;
                }
                match loc {
                    ItemLocation::PageSlot { page, slot } => {
                        match self
                            .board
                            .pages
                            .get(page)
                            .and_then(|p| p.slots.get(slot))
                            .cloned()
                        {
                            Some(Slot::Folder(_)) => {
                                self.open_folder = Some((page, slot));
                                self.folder_editing_title = false;
                                self.dirty = true;
                            }
                            Some(Slot::App(app)) => {
                                self.scene.trigger_hop(&app.id, motion);
                                self.launch_and_maybe_demote(&app);
                            }
                            None => {}
                        }
                    }
                    ItemLocation::FolderItem { page, folder, item } => {
                        if let Some(app) =
                            get_app(&self.board, ItemLocation::FolderItem { page, folder, item })
                                .cloned()
                        {
                            self.scene.trigger_hop(&app.id, motion);
                            self.launch_and_maybe_demote(&app);
                        }
                    }
                    ItemLocation::Dock { index } => {
                        if let Some(app) = self.board.dock.get(index).cloned() {
                            self.scene.trigger_hop(&app.id, motion);
                            self.launch_and_maybe_demote(&app);
                        }
                    }
                }
            }
        }
    }

    fn begin_drag(&mut self, loc: ItemLocation, cursor_dip: (f32, f32)) {
        let Some(slot) = self.slot_copy_at(loc) else {
            return;
        };
        let item_id = slot.id().to_string();
        let is_folder = slot.is_folder();
        let half = self.scene.layout.icon_size * 0.5;
        let motion = self.motion();
        self.scene
            .start_drag_visual(&slot, &mut self.icons, (half, half), motion);
        self.scene.move_drag_visual(cursor_dip, 0.0, motion);
        self.dragging = Some(DragState {
            from: loc,
            item_id,
            is_folder,
            last_x: cursor_dip.0,
            last_time: Instant::now(),
            edge_dir: 0,
        });
        self.dirty = true;
    }

    fn cancel_drag(&mut self) {
        if self.dragging.take().is_some() {
            let m = self.motion();
            self.scene.stop_drag_visual(m);
            self.scene.set_merge_target(None, m);
            self.dirty = true;
        }
        self.pending_press = None;
        self.dim_dragging = false;
    }

    fn commit_drag(&mut self, drag: DragState, intent: DragIntent) {
        let motion = self.motion();
        let mut changed = false;
        let mut dock_changed = false;

        match intent {
            DragIntent::MergeIntoSlot { page, slot } => {
                if merge_into_folder(&mut self.board, drag.from, page, slot, "Folder").is_some() {
                    changed = true;
                }
            }
            DragIntent::InsertIntoFolder { page, slot } => {
                if insert_into_folder(&mut self.board, drag.from, page, slot).is_some() {
                    changed = true;
                }
            }
            DragIntent::DropToDock { index } => {
                if !self.scene.show_dock {
                    // Dragging an app down to the Glass Taskbar pins a copy without deleting from folder/page.
                    if let Some(app) = get_app(&self.board, drag.from).cloned() {
                        changed = pin_app_to_dock(&mut self.board, app);
                        dock_changed = changed;
                    }
                } else {
                    changed = move_to_dock(&mut self.board, drag.from, index);
                    dock_changed = changed;
                }
            }
            DragIntent::ReorderInPage { page, index } => match drag.from {
                ItemLocation::PageSlot { page: fp, slot: fs } => {
                    changed = move_slot(&mut self.board, fp, fs, page, index);
                }
                ItemLocation::Dock { index: di } => {
                    changed = move_from_dock(&mut self.board, di, page, index);
                    dock_changed = changed;
                }
                ItemLocation::FolderItem {
                    page: fp,
                    folder,
                    item,
                } => {
                    changed = extract_from_folder(&mut self.board, fp, folder, item, page, index);
                    self.open_folder = None;
                }
            },
            DragIntent::ReorderInFolder { index } => {
                if let ItemLocation::FolderItem { page, folder, item } = drag.from {
                    changed = reorder_in_folder(&mut self.board, page, folder, item, index);
                }
            }
            DragIntent::ExtractFromFolder { page, index } => {
                if let ItemLocation::FolderItem {
                    page: fp,
                    folder,
                    item,
                } = drag.from
                {
                    changed = extract_from_folder(&mut self.board, fp, folder, item, page, index);
                    self.open_folder = None;
                }
            }
            DragIntent::EdgePageFlip { .. } => {}
        }

        if changed {
            self.save();
            self.scene.trigger_bounce(&drag.item_id, motion);
            if dock_changed {
                self.refresh_windows();
                self.taskbar_dirty = true;
            }
        }
        self.dirty = true;
    }

    fn on_wheel(&mut self, delta: i32, _horizontal: bool) {
        if self.drawer.is_some()
            && self
                .scene
                .layout
                .drawer_rect
                .contains(self.last_cursor_dip.0, self.last_cursor_dip.1)
        {
            if let Some(DrawerMode::AddApp { ref mut scroll, .. }) = self.drawer {
                let step: i32 = if delta > 0 { -2 } else { 2 };
                let next = (*scroll as i32 + step).max(0) as usize;
                *scroll = next.min(self.catalog.len().saturating_sub(1));
                self.dirty = true;
                return;
            }
            let step = if delta > 0 { -48.0 } else { 48.0 };
            let next = (self.drawer_scroll + step).clamp(0.0, self.scene.drawer_max_scroll);
            if (next - self.drawer_scroll).abs() > 0.5 {
                self.drawer_scroll = next;
                self.dirty = true;
            }
            return;
        }
        if self.open_folder.is_some() || !self.search_query.trim().is_empty() {
            return;
        }
        if delta < 0 && self.current_page + 1 < self.board.pages.len() {
            self.current_page += 1;
            self.dirty = true;
        } else if delta > 0 && self.current_page > 0 {
            self.current_page -= 1;
            self.dirty = true;
        }
    }

    fn commit_active_title_edit(&mut self) {
        if self.folder_editing_title {
            if let Some((fp, fs)) = self.open_folder {
                rename_folder(&mut self.board, fp, fs, &self.folder_title_draft);
                self.save();
            }
            self.folder_editing_title = false;
        }
        if let Some((fp, fs)) = self.editing_folder_card.take() {
            rename_folder(&mut self.board, fp, fs, &self.folder_title_draft);
            self.save();
        }
    }

    fn on_key(&mut self, vk: u16) {
        match vk {
            // VK_ESCAPE
            0x1B => {
                if self
                    .taskbar_ui
                    .as_ref()
                    .is_some_and(|u| u.menu_open() || u.overflow_open())
                {
                    self.close_taskbar_popovers();
                    return;
                } else if self.context_menu.is_some() {
                    self.context_menu = None;
                } else if self.folder_editing_title || self.editing_folder_card.is_some() {
                    self.folder_editing_title = false;
                    self.editing_folder_card = None;
                } else if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_focused = false;
                    self.update_search();
                } else if self.drawer.is_some() {
                    self.drawer = None;
                    self.taskbar_dirty = true;
                } else if self.open_folder.is_some() {
                    self.open_folder = None;
                } else if self.edit_mode {
                    self.edit_mode = false;
                    self.taskbar_dirty = true;
                } else if self.desktop_mode == DesktopMode::Overlay {
                    self.exit_overlay();
                    return;
                } else {
                    // Already on persistent Desktop with nothing modal open: keep Desktop visible.
                    return;
                }
                self.dirty = true;
            }
            // VK_F2
            0x71 => {
                self.edit_mode = !self.edit_mode;
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            // VK_RETURN
            0x0D => {
                if self.folder_editing_title || self.editing_folder_card.is_some() {
                    self.commit_active_title_edit();
                    self.dirty = true;
                } else if matches!(self.drawer, Some(DrawerMode::EditItem { .. })) {
                    self.execute_action(HitAction::SaveItemEdit);
                } else if !self.search_query.trim().is_empty() {
                    if let Some(res) = self.search_results.first().cloned() {
                        self.launch_and_maybe_demote(&res.item);
                    }
                }
            }
            // VK_BACK
            0x08 => {
                if self.folder_editing_title || self.editing_folder_card.is_some() {
                    self.folder_title_draft.pop();
                    self.dirty = true;
                } else if let Some(DrawerMode::EditItem { ref mut name, .. }) = self.drawer {
                    name.pop();
                    self.dirty = true;
                } else if !self.search_query.is_empty() {
                    self.search_query.pop();
                    self.update_search();
                    self.dirty = true;
                }
            }
            // VK_LEFT / VK_RIGHT
            0x25 if !self.is_typing() && self.current_page > 0 => {
                self.current_page -= 1;
                self.dirty = true;
            }
            0x27 if !self.is_typing() && self.current_page + 1 < self.board.pages.len() => {
                self.current_page += 1;
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn on_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        if self.folder_editing_title || self.editing_folder_card.is_some() {
            if self.folder_title_draft.chars().count() < 28 {
                self.folder_title_draft.push(ch);
                self.dirty = true;
            }
            return;
        }
        if let Some(DrawerMode::EditItem { ref mut name, .. }) = self.drawer {
            if name.chars().count() < 40 {
                name.push(ch);
                self.dirty = true;
            }
            return;
        }
        if self.drawer.is_some() {
            return;
        }
        self.search_focused = true;
        self.search_query.push(ch);
        self.update_search();
        self.dirty = true;
    }

    fn on_drop_files(&mut self, paths: Vec<PathBuf>) {
        if matches!(self.drawer, Some(DrawerMode::BackgroundStudio)) {
            for p in &paths {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                if let Some(kind) = CustomBgType::from_extension(ext) {
                    if self.import_custom_bg(p, kind) {
                        return;
                    }
                }
            }
        }
        let mut added = false;
        for p in paths {
            if let Some(item) = resolve_dropped_path(&p) {
                add_app(&mut self.board, self.current_page, item);
                added = true;
            }
        }
        if added {
            self.save();
            self.dirty = true;
        }
    }

    fn import_custom_bg(&mut self, src: &std::path::Path, kind: CustomBgType) -> bool {
        let copied = copy_to_backgrounds(src).unwrap_or_else(|_| src.to_path_buf());
        let path_str = copied.to_string_lossy().to_string();
        let name = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Custom")
            .to_string();
        let id = make_id("bg", &path_str);
        let entry = CustomBackground {
            id,
            name,
            kind,
            path: path_str,
        };
        let bg_kind = entry.to_background_kind();
        self.board.custom_backgrounds.push(entry);
        self.set_background(bg_kind);
        true
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_FRAME => {
                let now = Instant::now();
                self.scene.gc_fx(now);
                if let Some(ref mut ui) = self.taskbar_ui {
                    ui.gc_fx(now);
                }
                self.update_frame_timer();
            }
            TIMER_LONG_PRESS => {
                kill_timer(self.host, TIMER_LONG_PRESS);
                if let Some(ref p) = self.pending_press {
                    if let PressKind::Item { loc, .. } = p.kind {
                        self.edit_mode = true;
                        self.taskbar_dirty = true;
                        self.begin_drag(loc, p.start_dip);
                    }
                }
            }
            TIMER_EDGE_FLIP => {
                kill_timer(self.host, TIMER_EDGE_FLIP);
                if let Some(ref mut d) = self.dragging {
                    if d.edge_dir < 0 && self.current_page > 0 {
                        self.current_page -= 1;
                        self.dirty = true;
                    } else if d.edge_dir > 0 {
                        if self.current_page + 1 >= self.board.pages.len() {
                            add_empty_page(&mut self.board);
                        }
                        self.current_page += 1;
                        self.dirty = true;
                    }
                    d.edge_dir = 0;
                }
            }
            TIMER_ZORDER_GUARD => {
                if self.desktop_mode == DesktopMode::Desktop {
                    sync_desktop_zorder(self.desktop);
                }
                if self.zorder_followups_left > 1 && self.desktop_mode == DesktopMode::Desktop {
                    self.zorder_followups_left -= 1;
                    set_timer(self.host, TIMER_ZORDER_GUARD, 300);
                } else {
                    self.zorder_followups_left = 0;
                    kill_timer(self.host, TIMER_ZORDER_GUARD);
                }
            }
            TIMER_SHELL_CHECK => {
                if self.desktop_mode == DesktopMode::Desktop {
                    sync_desktop_zorder(self.desktop);
                }
                self.check_work_area_strip();
                self.refresh_fullscreen_and_power();
            }
            TIMER_TASKBAR_CLOCK => {
                self.taskbar_dirty = true;
                self.arm_clock_timer();
            }
            TIMER_TASKBAR_TOOLTIP => {
                kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
                if let Some(target) = self.pending_tb_tooltip.take() {
                    if self.taskbar_hovered.as_ref() == Some(&target) {
                        let clk = read_local_clock(self.use_24h);
                        let motion = self.motion();
                        if let Some(ref mut ui) = self.taskbar_ui {
                            ui.show_tooltip(&target, &self.taskbar_entries, &clk.date_long, motion);
                        }
                        self.update_frame_timer();
                    }
                }
            }
            TIMER_REHIDE_FOLLOWUP => {
                kill_timer(self.host, TIMER_REHIDE_FOLLOWUP);
                if !self.trial {
                    if self.taskbar_ui.is_some() {
                        shell_native::rehide_taskbar();
                    }
                    shell_native::rehide_desktop_icons();
                }
            }
            _ => {}
        }
    }

    fn execute_action(&mut self, action: HitAction) {
        match action {
            HitAction::ToggleEdit => {
                self.edit_mode = !self.edit_mode;
                self.commit_active_title_edit();
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::OpenAddDrawer => {
                if matches!(self.drawer, Some(DrawerMode::AddApp { .. })) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::AddApp {
                        filter: String::new(),
                        scroll: 0,
                    });
                }
                self.dirty = true;
            }
            HitAction::OpenBgDrawer => {
                if matches!(self.drawer, Some(DrawerMode::BackgroundStudio)) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::BackgroundStudio);
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::OpenSettingsDrawer => {
                if matches!(self.drawer, Some(DrawerMode::Settings)) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::Settings);
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::CloseOverlay => self.exit_overlay(),
            HitAction::CloseDrawer => {
                self.drawer = None;
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::FocusSearch => {
                self.search_focused = true;
                self.dirty = true;
            }
            HitAction::ClearSearch => {
                self.search_query.clear();
                self.update_search();
                self.dirty = true;
            }
            HitAction::SelectPage(p) => {
                if p < self.board.pages.len() {
                    self.current_page = p;
                    self.dirty = true;
                }
            }
            HitAction::SelectBg(kind) => self.set_background(kind),
            HitAction::SetBgQuality(q) => {
                if self.board.settings.bg_quality != q {
                    self.board.settings.bg_quality = q;
                    self.save();
                    self.scene
                        .apply_background(&self.board.background, q, self.dark);
                    self.dirty = true;
                }
            }
            HitAction::UploadBg(kind) => {
                let filters: &[(&str, &str)] = match kind {
                    CustomBgType::Image => &[("Images", "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif")],
                    CustomBgType::Video => &[("Videos", "*.mp4;*.webm;*.mov;*.m4v;*.wmv;*.mkv")],
                    CustomBgType::Model3D => &[("3D Wavefront OBJ", "*.obj")],
                    CustomBgType::Shader => &[("HLSL Pixel Shaders", "*.hlsl;*.ps")],
                };
                if let Some(src) = open_file_dialog(self.desktop, "Choose Background File", filters)
                {
                    self.import_custom_bg(&src, kind);
                }
            }
            HitAction::DeleteCustomBg(id) => {
                self.board.custom_backgrounds.retain(|b| b.id != id);
                if self.board.background.active.custom_id() == Some(id.as_str()) {
                    self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk));
                } else {
                    self.save();
                    self.dirty = true;
                }
            }
            HitAction::ToggleParallax => {
                self.board.background.parallax = !self.board.background.parallax;
                self.save();
                self.scene.apply_background(
                    &self.board.background,
                    self.board.settings.bg_quality,
                    self.dark,
                );
                self.dirty = true;
            }
            HitAction::AddCatalogApp(idx) => {
                if let Some(app) = self.catalog.get(idx).cloned() {
                    add_app(&mut self.board, self.current_page, app);
                    self.save();
                    self.dirty = true;
                }
            }
            HitAction::AddCustomFile => {
                if let Some(path) = open_file_dialog(
                    self.desktop,
                    "Add Application or Shortcut",
                    &[
                        ("Applications & Shortcuts", "*.exe;*.lnk;*.url;*.bat;*.cmd"),
                        ("All Files", "*.*"),
                    ],
                ) {
                    if let Some(item) = resolve_dropped_path(&path) {
                        add_app(&mut self.board, self.current_page, item);
                        self.save();
                        self.dirty = true;
                    }
                }
            }
            HitAction::NewFolderCard => {
                let (fp, _) = create_empty_folder(
                    &mut self.board,
                    self.current_page,
                    "New Folder",
                    FolderSize::Medium,
                );
                self.current_page = fp;
                self.save();
                self.dirty = true;
            }
            HitAction::SmartGroupFolders => {
                regroup_board_into_folders(&mut self.board);
                self.current_page = 0;
                self.open_folder = None;
                self.save();
                self.dirty = true;
            }
            HitAction::NewEmptyPage => {
                self.current_page = add_empty_page(&mut self.board);
                self.save();
                self.dirty = true;
            }
            HitAction::SetHotkey(hk) => {
                if self.hotkey.register(hk).is_ok() {
                    self.board.settings.hotkey = hk;
                    self.tray
                        .set_tooltip(&format!("SmoothDeck ({})", format_hotkey(hk)));
                    self.save();
                    self.dirty = true;
                }
            }
            HitAction::SetGrid(c, r) => {
                self.board.settings.cols = c;
                self.board.settings.rows = r;
                self.save();
                self.dirty = true;
            }
            HitAction::SetUiScale(sc) => {
                self.board.settings.ui_scale = sc.clamp(0.75, 1.50);
                self.save();
                self.rebuild_for_monitor(self.monitor);
            }
            HitAction::SetMotionStyle(st) => {
                self.board.settings.motion_style = st;
                self.save();
                self.dirty = true;
            }
            HitAction::SetMotionSpeed(sp) => {
                self.board.settings.motion_speed = sp;
                self.save();
                self.dirty = true;
            }
            HitAction::SetTheme(tm) => {
                self.board.settings.theme = tm;
                self.save();
                self.dark = effective_dark(&self.board.settings);
                self.scene.refresh_palette(self.dark);
                self.scene.apply_background(
                    &self.board.background,
                    self.board.settings.bg_quality,
                    self.dark,
                );
                if let Some(ref mut ui) = self.taskbar_ui {
                    ui.refresh_theme(self.dark, self.accent, self.transparency);
                }
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::ToggleCloseOnLaunch => {
                self.board.settings.close_on_launch = !self.board.settings.close_on_launch;
                self.save();
                self.dirty = true;
            }
            HitAction::ToggleStartup => {
                let next = !startup_enabled();
                set_startup(next);
                self.board.settings.launch_at_startup = next;
                self.save();
                self.dirty = true;
            }
            HitAction::ToggleTaskbar => {
                self.board.settings.taskbar_enabled = !self.board.settings.taskbar_enabled;
                self.save();
                self.reconcile_taskbar_enabled();
            }
            HitAction::ToggleTaskbarMagnify => {
                self.board.settings.taskbar_magnify = !self.board.settings.taskbar_magnify;
                self.save();
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::RestoreNativeShell => self.restore_and_quit(),
            HitAction::PickCustomIcon => {
                if let Some(p) = open_file_dialog(
                    self.desktop,
                    "Choose Custom Icon",
                    &[("Images & Icons", "*.png;*.ico;*.jpg;*.jpeg;*.webp")],
                ) {
                    if let Some(DrawerMode::EditItem {
                        ref mut icon_path, ..
                    }) = self.drawer
                    {
                        *icon_path = Some(p.to_string_lossy().to_string());
                    }
                    self.dirty = true;
                }
            }
            HitAction::SaveItemEdit => {
                if let Some(DrawerMode::EditItem {
                    loc,
                    name,
                    icon_path,
                    ..
                }) = self.drawer.take()
                {
                    rename_item(&mut self.board, loc, &name);
                    match loc {
                        ItemLocation::PageSlot { page, slot } => {
                            if let Some(Slot::App(a)) = self
                                .board
                                .pages
                                .get_mut(page)
                                .and_then(|p| p.slots.get_mut(slot))
                            {
                                a.icon_path = icon_path;
                                self.icons.invalidate(a);
                            }
                        }
                        ItemLocation::FolderItem { page, folder, item } => {
                            if let Some(Slot::Folder(f)) = self
                                .board
                                .pages
                                .get_mut(page)
                                .and_then(|p| p.slots.get_mut(folder))
                            {
                                if let Some(a) = f.items.get_mut(item) {
                                    a.icon_path = icon_path;
                                    self.icons.invalidate(a);
                                }
                            }
                        }
                        ItemLocation::Dock { index } => {
                            if let Some(a) = self.board.dock.get_mut(index) {
                                a.icon_path = icon_path;
                                self.icons.invalidate(a);
                            }
                        }
                    }
                    self.save();
                    self.refresh_windows();
                    self.taskbar_dirty = true;
                }
                self.dirty = true;
            }
            HitAction::DeleteEditingItem => {
                if let Some(DrawerMode::EditItem { loc, .. }) = self.drawer.take() {
                    remove_item(&mut self.board, loc);
                    self.save();
                    self.refresh_windows();
                    self.taskbar_dirty = true;
                }
                self.dirty = true;
            }
            HitAction::FocusItemName => {}
            HitAction::ScrollAddList(delta) => {
                if let Some(DrawerMode::AddApp { ref mut scroll, .. }) = self.drawer {
                    let next = (*scroll as i32 + delta).max(0) as usize;
                    *scroll = next.min(self.catalog.len().saturating_sub(1));
                    self.dirty = true;
                }
            }
            HitAction::FolderTitleEdit => {
                if let Some((fp, fs)) = self.open_folder {
                    if let Some(f) = get_folder(&self.board, fp, fs) {
                        self.folder_title_draft = f.name.clone();
                        self.folder_editing_title = true;
                        self.dirty = true;
                    }
                }
            }
            HitAction::ContextAction(cmd) => self.execute_context_cmd(cmd),
        }
    }

    fn execute_context_cmd(&mut self, cmd: ContextCmd) {
        let target = self.context_target.take();
        self.context_menu = None;

        match cmd {
            ContextCmd::Open => {
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        self.launch_and_maybe_demote(&app);
                    }
                }
            }
            ContextCmd::OpenAdmin => {
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        launch_app(self.desktop, &app.target, true);
                        if self.desktop_mode == DesktopMode::Overlay
                            && self.board.settings.close_on_launch
                        {
                            self.exit_overlay();
                        }
                    }
                }
            }
            ContextCmd::OpenFolderModal => {
                if let Some(ItemLocation::PageSlot { page, slot }) = target {
                    self.open_folder = Some((page, slot));
                    self.folder_editing_title = false;
                }
            }
            ContextCmd::EditItem => {
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        self.open_drawer(DrawerMode::EditItem {
                            loc,
                            name: app.name,
                            target_summary: app.target.display_summary(),
                            icon_path: app.icon_path,
                        });
                    } else if let ItemLocation::PageSlot { page, slot } = loc {
                        if let Some(f) = get_folder(&self.board, page, slot) {
                            self.open_drawer(DrawerMode::EditItem {
                                loc,
                                name: f.name.clone(),
                                target_summary: format!(
                                    "Folder ({}, {} items)",
                                    f.size.label(),
                                    f.items.len()
                                ),
                                icon_path: None,
                            });
                        }
                    }
                }
            }
            ContextCmd::SetFolderSize(sz) => {
                if let Some(ItemLocation::PageSlot { page, slot }) = target {
                    if set_folder_size(&mut self.board, page, slot, sz) {
                        self.save();
                    }
                }
            }
            ContextCmd::NewFolderCard => {
                let (fp, _) = create_empty_folder(
                    &mut self.board,
                    self.current_page,
                    "New Folder",
                    FolderSize::Medium,
                );
                self.current_page = fp;
                self.save();
            }
            ContextCmd::SmartGroupFolders => {
                regroup_board_into_folders(&mut self.board);
                self.current_page = 0;
                self.open_folder = None;
                self.save();
            }
            ContextCmd::ToggleEditMode => {
                self.edit_mode = !self.edit_mode;
                self.taskbar_dirty = true;
            }
            ContextCmd::RemoveItem => {
                if let Some(loc) = target {
                    remove_item(&mut self.board, loc);
                    self.save();
                    self.refresh_windows();
                    self.taskbar_dirty = true;
                }
            }
            ContextCmd::MoveToDock => {
                // Copy-pin to Taskbar without deleting from its Bento folder/page.
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        if pin_app_to_dock(&mut self.board, app) {
                            self.save();
                            self.refresh_windows();
                            self.taskbar_dirty = true;
                        }
                    }
                }
            }
            ContextCmd::NewPage => {
                self.current_page = add_empty_page(&mut self.board);
                self.save();
            }
            ContextCmd::OpenBgStudio => self.open_drawer(DrawerMode::BackgroundStudio),
            ContextCmd::OpenSettings => self.open_drawer(DrawerMode::Settings),
            ContextCmd::RescanApps => {
                self.catalog = discover_installed_apps();
                self.update_search();
            }
        }
        self.dirty = true;
    }

    fn open_item_context_menu(&mut self, loc: ItemLocation, at_dip: (f32, f32)) {
        self.context_target = Some(loc);
        let folder_opt = match loc {
            ItemLocation::PageSlot { page, slot } => {
                get_folder(&self.board, page, slot).map(|f| f.size)
            }
            _ => None,
        };
        let in_dock = matches!(loc, ItemLocation::Dock { .. });
        let mut items = Vec::new();
        if let Some(cur_size) = folder_opt {
            items.push(("Open Full View".into(), ContextCmd::OpenFolderModal, false));
            items.push(("Rename Folder...".into(), ContextCmd::EditItem, false));
            for sz in FolderSize::ALL {
                let prefix = if sz == cur_size { "● " } else { "   " };
                items.push((
                    format!("{prefix}Size: {}", sz.label()),
                    ContextCmd::SetFolderSize(sz),
                    false,
                ));
            }
            items.push((
                if self.edit_mode {
                    "Exit Edit Mode".into()
                } else {
                    "Edit Layout".into()
                },
                ContextCmd::ToggleEditMode,
                false,
            ));
            items.push(("Remove Folder".into(), ContextCmd::RemoveItem, true));
        } else {
            items.push(("Open".into(), ContextCmd::Open, false));
            items.push(("Run as Administrator".into(), ContextCmd::OpenAdmin, false));
            items.push(("Edit Entry...".into(), ContextCmd::EditItem, false));
            if !in_dock {
                items.push(("Pin to Taskbar".into(), ContextCmd::MoveToDock, false));
            }
            items.push((
                if self.edit_mode {
                    "Exit Edit Mode".into()
                } else {
                    "Edit Layout".into()
                },
                ContextCmd::ToggleEditMode,
                false,
            ));
            items.push(("Remove".into(), ContextCmd::RemoveItem, true));
        }

        self.context_menu = Some(ContextMenuState {
            origin_dip: at_dip,
            items,
        });
        self.dirty = true;
    }

    fn launch_and_maybe_demote(&mut self, app: &AppItem) {
        launch_app(self.desktop, &app.target, false);
        if self.desktop_mode == DesktopMode::Overlay && self.board.settings.close_on_launch {
            self.exit_overlay();
        }
    }

    fn hit_ui_action(&self, pt: (f32, f32)) -> Option<HitAction> {
        for hz in self.scene.hits.iter().rev() {
            if hz.rect.contains(pt.0, pt.1) {
                return Some(hz.action.clone());
            }
        }
        None
    }

    fn hit_test_board(&self, pt: (f32, f32)) -> Option<HitTarget> {
        let l = &self.scene.layout;

        // Open folder modal takes top priority.
        if let Some((fp, fs)) = self.open_folder {
            if let Some(f) = get_folder(&self.board, fp, fs) {
                let modal = l.folder_modal_rect(f.items.len());
                for (i, item) in f.items.iter().enumerate() {
                    let r = l.folder_item_rect(modal, i, f.items.len());
                    if r.contains(pt.0, pt.1) {
                        let icon_r = rect(
                            r.cx() - l.icon_size * 0.5,
                            r.y + 6.0,
                            l.icon_size,
                            l.icon_size,
                        );
                        let del_hit =
                            (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 12.0;
                        return Some(HitTarget::Item {
                            loc: ItemLocation::FolderItem {
                                page: fp,
                                folder: fs,
                                item: i,
                            },
                            item_id: item.id.clone(),
                            on_delete_badge: del_hit,
                        });
                    }
                }
            }
            return None;
        }

        // In-desktop Dock items (only when Glass Taskbar is disabled).
        if self.scene.show_dock {
            for (i, item) in self.board.dock.iter().enumerate() {
                let r = l.dock_slot_rect(i);
                if r.inset(-4.0, -4.0).contains(pt.0, pt.1) {
                    let del_hit = (pt.0 - (r.x + 8.0)).hypot(pt.1 - (r.y + 8.0)) <= 12.0;
                    return Some(HitTarget::Item {
                        loc: ItemLocation::Dock { index: i },
                        item_id: item.id.clone(),
                        on_delete_badge: del_hit,
                    });
                }
            }
        }

        // Current page Bento-packed slots
        let sz_badge_w = (48.0 * self.text_scale.sqrt()).round().clamp(48.0, 78.0);
        if let Some(page) = self.board.pages.get(self.current_page) {
            let placed = pack_page_slots(&page.slots, l.cols, l.rows);
            for p in placed {
                let slot = &page.slots[p.slot_idx];
                match slot {
                    Slot::Folder(folder) if folder.size.is_expanded() => {
                        let card = l.card_rect(&p);
                        if !card.contains(pt.0, pt.1) {
                            continue;
                        }
                        let hdr = l.card_header_rect(card, folder.size);
                        if hdr.contains(pt.0, pt.1) {
                            let del_hit = self.edit_mode
                                && (pt.0 - (card.x + 13.0)).hypot(pt.1 - hdr.cy()) <= 12.0;
                            let resize_hit =
                                self.edit_mode && pt.0 >= card.right() - sz_badge_w - 14.0;
                            return Some(HitTarget::FolderHeader {
                                page: self.current_page,
                                slot: p.slot_idx,
                                on_delete: del_hit,
                                on_resize: resize_hit,
                            });
                        }

                        // Direct inner child tiles
                        let cap = folder.size.direct_capacity();
                        let has_overflow = folder.items.len() > cap;
                        let direct_count = if has_overflow {
                            cap.saturating_sub(1)
                        } else {
                            folder.items.len()
                        };
                        for idx in 0..direct_count {
                            let tr = l.card_inner_tile_rect(card, folder.size, idx);
                            if tr.contains(pt.0, pt.1) {
                                let icon_sz = l.card_inner_icon_size(card, folder.size);
                                let ix = tr.cx() - icon_sz * 0.5;
                                let iy = if l.card_inner_show_label(tr) {
                                    tr.y + 4.0
                                } else {
                                    tr.cy() - icon_sz * 0.5
                                };
                                let del_hit = self.edit_mode
                                    && (pt.0 - (ix + 6.0)).hypot(pt.1 - (iy + 6.0)) <= 10.0;
                                return Some(HitTarget::Item {
                                    loc: ItemLocation::FolderItem {
                                        page: self.current_page,
                                        folder: p.slot_idx,
                                        item: idx,
                                    },
                                    item_id: folder.items[idx].id.clone(),
                                    on_delete_badge: del_hit,
                                });
                            }
                        }
                        if has_overflow {
                            let tr = l.card_inner_tile_rect(card, folder.size, direct_count);
                            if tr.contains(pt.0, pt.1) {
                                return Some(HitTarget::FolderOverflow {
                                    page: self.current_page,
                                    slot: p.slot_idx,
                                });
                            }
                        }
                        return Some(HitTarget::FolderEmpty {
                            page: self.current_page,
                            slot: p.slot_idx,
                        });
                    }
                    _ => {
                        let cell = l.placed_rect(&p);
                        let tr = l.tile_rect_in(cell);
                        if tr.contains(pt.0, pt.1) {
                            let icon_r = l.slot_icon_rect_in(cell);
                            let del_hit =
                                (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 12.0;
                            return Some(HitTarget::Item {
                                loc: ItemLocation::PageSlot {
                                    page: self.current_page,
                                    slot: p.slot_idx,
                                },
                                item_id: slot.id().to_string(),
                                on_delete_badge: del_hit,
                            });
                        }
                    }
                }
            }
        }
        None
    }

    fn slot_copy_at(&self, loc: ItemLocation) -> Option<Slot> {
        match loc {
            ItemLocation::PageSlot { page, slot } => {
                self.board.pages.get(page)?.slots.get(slot).cloned()
            }
            ItemLocation::FolderItem { page, folder, item } => {
                get_app(&self.board, ItemLocation::FolderItem { page, folder, item })
                    .cloned()
                    .map(Slot::App)
            }
            ItemLocation::Dock { index } => self.board.dock.get(index).cloned().map(Slot::App),
        }
    }

    fn is_typing(&self) -> bool {
        self.folder_editing_title
            || self.editing_folder_card.is_some()
            || matches!(self.drawer, Some(DrawerMode::EditItem { .. }))
            || !self.search_query.is_empty()
    }
}

enum HitTarget {
    Item {
        loc: ItemLocation,
        item_id: String,
        on_delete_badge: bool,
    },
    FolderHeader {
        page: usize,
        slot: usize,
        on_delete: bool,
        on_resize: bool,
    },
    FolderOverflow {
        page: usize,
        slot: usize,
    },
    FolderEmpty {
        page: usize,
        slot: usize,
    },
}

fn effective_dark(s: &Settings) -> bool {
    match s.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark_theme(),
    }
}

fn native_taskbar_offset_px(trial: bool, monitor: &MonitorInfo) -> i32 {
    if !trial {
        return 0;
    }
    (monitor.y + monitor.h - monitor.work.3).max(0)
}

fn taskbar_monitor_info(monitor: &MonitorInfo, native_bar_px: i32) -> MonitorInfo {
    MonitorInfo {
        h: (monitor.h - native_bar_px.max(0)).max(200),
        ..*monitor
    }
}

fn compute_desktop_bottom_inset(
    taskbar_active: bool,
    text_scale: f32,
    native_bar_px: i32,
    eff_scale: f32,
) -> f32 {
    let native_dip = if native_bar_px > 0 {
        native_bar_px as f32 / eff_scale.max(0.75)
    } else {
        0.0
    };
    let glass_dip = if taskbar_active {
        reserved_bottom_dip(text_scale)
    } else {
        0.0
    };
    native_dip + glass_dip
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn create_taskbar_stack(
    gfx: &std::rc::Rc<smooth_compose::Gfx>,
    monitor: &MonitorInfo,
    native_bar_px: i32,
    ui_scale: f32,
    text_scale: f32,
    dark: bool,
    accent: Color,
    transparency: bool,
) -> windows::core::Result<(Option<TaskbarWindowPair>, Option<TaskbarUi>, i32)> {
    let pair = TaskbarWindowPair::new(monitor, native_bar_px)?;
    let tb_mon = taskbar_monitor_info(monitor, native_bar_px);
    let ui = TaskbarUi::new(
        gfx.clone(),
        pair.show_hwnd(),
        tb_mon,
        ui_scale,
        text_scale,
        dark,
        accent,
        transparency,
    )?;
    let strip_px = (reserved_bottom_dip(text_scale) * ui.scale()).round() as i32;
    Ok((Some(pair), Some(ui), strip_px))
}

fn system_uses_24h_clock() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(r"Control Panel\International"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return true;
        }
        let mut buf = [0u16; 64];
        let mut size = (buf.len() * 2) as u32;
        let mut kind = REG_SZ;
        let ok = RegQueryValueExW(
            hkey,
            &HSTRING::from("sShortTime"),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok && kind == REG_SZ && size >= 2 {
            let units = (size as usize / 2).min(buf.len());
            let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
            let fmt = String::from_utf16_lossy(&buf[..end]);
            fmt.contains('H')
        } else {
            true
        }
    }
}

fn read_local_clock(use_24h: bool) -> ClockStrings {
    const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const DAYS_LONG: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS_LONG: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];

    let mut st = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut st);
    }

    let dow = (st.wDayOfWeek as usize).min(6);
    let mon_idx = (st.wMonth.saturating_sub(1) as usize).min(11);
    let date_short = format!("{} {}", DAYS_SHORT[dow], st.wDay);
    let date_long = format!(
        "{}, {} {}, {}",
        DAYS_LONG[dow], MONTHS_LONG[mon_idx], st.wDay, st.wYear
    );

    let (time_str, template_time) = if use_24h {
        (
            format!("{:02}:{:02}", st.wHour, st.wMinute),
            "88:88".to_string(),
        )
    } else {
        let pm = st.wHour >= 12;
        let h12 = match st.wHour % 12 {
            0 => 12,
            h => h,
        };
        (
            format!("{h12}:{:02} {}", st.wMinute, if pm { "PM" } else { "AM" }),
            "12:88 PM".to_string(),
        )
    };

    let rem_ms = (60u32.saturating_sub(st.wSecond as u32) * 1000)
        .saturating_sub(st.wMilliseconds as u32)
        .clamp(150, 60_500);

    ClockStrings {
        date_short,
        date_long,
        time_str,
        template_date: "Wed 28".to_string(),
        template_time,
        ms_until_next_minute: rem_ms,
    }
}
