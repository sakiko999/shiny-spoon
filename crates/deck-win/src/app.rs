//! Main application state machine coordinating SmoothDeck's persistent Windows 11
//! Bento Desktop, floating Glass Taskbar, live window tracker, and native shell takeover.

mod cards;
mod desktop_input;
mod input;
mod navigation;
mod taskbar_input;
mod workspace_menu;

use crate::appearance::Appearance;
use crate::apps::{discover_installed_apps, import_paths, launch_app};
use crate::hotkey::HotkeyManager;
use crate::icons::IconStore;
use crate::power::BackgroundPolicy;
use crate::scene::{ContextCmd, ContextMenuState, DrawerMode, HitAction, Scene};
use crate::shell_native::{self, WorkAreaStrip};
use crate::taskbar_host::TaskbarWindowPair;
use crate::taskbar_ui::{TaskbarRenderState, TaskbarUi};
use crate::tray::{
    TrayIcon, CMD_BG_AURORA, CMD_BG_CRYSTAL, CMD_BG_CYBER, CMD_BG_GLASS, CMD_BG_LIVE,
    CMD_BG_NEBULA, CMD_BG_STUDIO, CMD_CARDS_EXPORT, CMD_CARDS_INSTALL, CMD_CARDS_REMOVE,
    CMD_CARDS_SHOW, CMD_EDIT, CMD_QUIT, CMD_RESCAN, CMD_RESTORE_SHELL, CMD_SETTINGS, CMD_STARTUP,
    CMD_THEME_EXPORT, CMD_THEME_IMPORT, CMD_THEME_RESET, CMD_THEME_RESTORE, CMD_TOGGLE,
    CMD_WORKSPACE_CAPTURE, CMD_WORKSPACE_KEEP, CMD_WORKSPACE_PREVIEW, CMD_WORKSPACE_RESTORE,
};
use crate::win_tracker::{self, TrackerEvent, WindowTracker};
use crate::win_util::{
    backgrounds_dir, board_path, monitor_primary, open_file_dialog, set_startup, startup_enabled,
    text_scale_factor, MonitorInfo,
};
use crate::window::{
    create_desktop_window, create_host_window, kill_timer, move_desktop, next_event,
    set_desktop_mode, set_timer, show_desktop_initial, sync_desktop_zorder, DesktopMode,
    HSHELL_FLASH, HSHELL_RUDEAPPACTIVATED, TIMER_EDGE_FLIP, TIMER_FRAME, TIMER_LONG_PRESS,
    TIMER_REHIDE_FOLLOWUP, TIMER_SHELL_CHECK, TIMER_TASKBAR_CLOCK, TIMER_TASKBAR_TOOLTIP,
    TIMER_ZORDER_GUARD, WM_APPBAR,
};
use deck_core::assets::{change_background, BackgroundChange};
use deck_core::display::DisplayViews;
use deck_core::edit::{
    add_apps, add_empty_page, change_grid, create_empty_folder, get_app, get_folder,
    pin_app_to_dock, populate_initial_board, reflow_pages, regroup_board_into_folders, remove_item,
    resize_folder, EditError, EditHistory,
};
use deck_core::layout::SearchMove;
use deck_core::model::{
    AppItem, BackgroundKind, Board, BuiltinPreset, CustomBgType, FolderSize, ItemLocation, Slot,
};
use deck_core::search::{search_apps, SearchResult};
use deck_core::store::{format_hotkey, BoardFile};
use deck_core::taskbar::{
    merge_taskbar_entries, reserved_bottom_dip, RunningWindow, TaskbarEntry, TaskbarHit,
};
use deck_core::theme::{Theme, ThemeFile};
use smooth_motion::Motion;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
};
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
    // May equal board.pages.len() until a successful drop creates this page.
    preview_page: usize,
    preview: Option<(deck_core::layout::DragIntent, Option<deck_core::Rect>)>,
}

#[derive(Debug, PartialEq)]
enum PressKind {
    Drawer {
        action: HitAction,
    },
    Item {
        loc: ItemLocation,
        item_id: String,
        on_delete_badge: bool,
    },
    FolderHeader {
        item_id: String,
        page: usize,
        slot: usize,
        on_delete: bool,
        on_resize: bool,
    },
    FolderOverflow {
        item_id: String,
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
    entry: Option<taskbar_input::EntrySnapshot>,
}

struct TaskbarPinDrag {
    from_pin_idx: usize,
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
    display_key: Option<String>,
    display_views: Option<DisplayViews>,
    desktop_mode: DesktopMode,

    text_scale: f32,
    appearance: Appearance,
    theme: Theme,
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
    layout: BoardFile,
    history: EditHistory,
    save_warned: bool,
    catalog: Vec<AppItem>,

    fullscreen_occluded: bool,
    appbar_fullscreen: bool,
    session_locked: bool,
    background_policy: BackgroundPolicy,
    zorder_followups_left: u8,
    shell_followups_left: u8,

    // Desktop interactive state
    current_page: usize,
    cards: Option<deck_core::cards::CardFile>,
    card_view: Option<crate::scene::CardView>,
    overview: Option<usize>,
    overview_press: Option<crate::scene::OverviewHit>,
    key_focus: Option<navigation::Focus>,
    edit_mode: bool,
    search_query: String,
    search_focused: bool,
    search_results: Vec<SearchResult>,
    search_selected: Option<usize>,
    open_folder: Option<(usize, usize)>,
    folder_page: usize,
    editing_folder_card: Option<(usize, usize)>,
    folder_editing_title: bool,
    folder_title_draft: String,
    drawer: Option<DrawerMode>,
    drawer_scroll: f32,
    context_menu: Option<ContextMenuState>,
    context_target: Option<ItemLocation>,
    pending_press: Option<PendingPress>,
    dragging: Option<DragState>,
    dim_drag_origin: Option<f32>,
    last_cursor_dip: (f32, f32),

    // Taskbar interactive state
    taskbar_hovered: Option<TaskbarHit>,
    pending_tb_tooltip: Option<TaskbarHit>,
    pending_tb_press: Option<PendingTaskbarPress>,
    pending_tb_overflow: Option<taskbar_input::EntrySnapshot>,
    taskbar_menu: Option<taskbar_input::MenuSession>,
    tb_pin_drag: Option<TaskbarPinDrag>,
    last_tb_cursor_dip: (f32, f32),

    dirty: bool,
    taskbar_dirty: bool,
    should_quit: bool,
}

const SEARCH_LIMIT: usize = 24;

/// Refreshes are different from typing a new query. If the selected launch
/// target disappeared, wait for explicit navigation before enabling Enter.
fn retained_selection(
    previous: &[SearchResult],
    selected: Option<usize>,
    current: &[SearchResult],
) -> Option<usize> {
    let key = previous.get(selected?)?.item.dedup_key();
    current.iter().position(|hit| hit.item.dedup_key() == key)
}

fn layout_error(error: std::io::Error) -> windows::core::Error {
    let message = format!("Could not load or save {}. Back up the profile and check permissions. With SmoothDeck closed, run smoothdeck.exe --diagnose before choosing a recovery method.\n\n{error}", board_path().display());
    windows::core::Error::new(windows::Win32::Foundation::E_FAIL, message)
}

fn can_open_overlay(locked: bool, appbar: bool, live_fullscreen: bool) -> bool {
    !locked && !appbar && !live_fullscreen
}

impl App {
    pub fn new(trial: bool) -> windows::core::Result<Self> {
        let path = board_path();
        let (mut layout, existing) = BoardFile::open(&path).map_err(layout_error)?;
        let host = create_host_window(trial)?;
        let monitor = monitor_primary().ok_or_else(|| {
            windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "No active primary monitor. Reconnect a display and try again.",
            )
        })?;
        let desktop = create_desktop_window(&monitor)?;

        let catalog = discover_installed_apps();
        let mut board = existing.unwrap_or_else(|| {
            let mut fresh = Board::default();
            populate_initial_board(&mut fresh, catalog.clone());
            fresh
        });
        // Older builds could leave cards outside the configured grid. The
        // profile save retains the original bytes before committing a repair.
        reflow_pages(&mut board);
        let display_key = crate::window::display_key(&monitor);
        let display_views =
            match DisplayViews::open(&crate::win_util::profile_dir().join("display_views.json")) {
                Ok(views) => Some(views),
                Err(error) => {
                    eprintln!("Leaving unavailable display views untouched ({error})");
                    None
                }
            };
        let current_page = display_views
            .as_ref()
            .and_then(|v| v.resume(display_key.as_deref()?, &mut board))
            .unwrap_or(0);
        let mut history = EditHistory::new(&board);
        history.record(&board, current_page);
        layout.save(&board).map_err(layout_error)?;

        let theme = ThemeFile::open(&crate::win_util::profile_dir().join("theme-state.json"))
            .map(|file| file.active().clone())
            .unwrap_or_else(|error| {
                eprintln!("Cannot load theme, using system defaults ({error})");
                Theme::default()
            });
        let text_scale = theme.text_scale(text_scale_factor());
        let appearance = Appearance::current(board.settings.theme, &theme);
        let use_24h = system_uses_24h_clock();

        let taskbar_active = board.settings.taskbar_enabled;
        let native_bar_px = native_taskbar_offset_px(trial, &monitor);
        let bottom_inset = compute_desktop_bottom_inset(
            taskbar_active,
            text_scale,
            native_bar_px,
            &monitor,
            board.settings.ui_scale,
        );

        let scene = Scene::new(
            desktop,
            monitor,
            appearance,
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
                appearance,
            )?
        } else {
            (None, None, 0)
        };

        let mut hotkey = HotkeyManager::new(host);
        if !trial {
            if let Err(error) = hotkey.register_exit() {
                crate::report_error(&format!("{error}\n\nThe existing key binding is unchanged. To exit without the tray, run smoothdeck.exe --quit. If Explorer recovery remains pending, run smoothdeck.exe --restore."));
            }
        }
        let tip = match hotkey.register(board.settings.hotkey) {
            Ok(()) => format!("SmoothDeck ({})", format_hotkey(board.settings.hotkey)),
            Err(_) => "SmoothDeck (overlay shortcut unavailable)".to_owned(),
        };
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
            appearance,
            theme,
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
            display_key,
            display_views,
            history,
            board,
            layout,
            save_warned: false,
            catalog,
            fullscreen_occluded: false,
            appbar_fullscreen: false,
            session_locked: false,
            background_policy: BackgroundPolicy::current(),
            zorder_followups_left: 0,
            shell_followups_left: 0,
            current_page,
            cards: deck_core::cards::CardFile::open(
                &crate::win_util::profile_dir().join("cards-state.json"),
            )
            .map_err(|e| eprintln!("Cannot load cards: {e}"))
            .ok(),
            card_view: None,
            overview: None,
            overview_press: None,
            key_focus: None,
            edit_mode: false,
            search_query: String::new(),
            search_focused: false,
            search_results: Vec::new(),
            search_selected: None,
            open_folder: None,
            folder_page: 0,
            editing_folder_card: None,
            folder_editing_title: false,
            folder_title_draft: String::new(),
            drawer: None,
            drawer_scroll: 0.0,
            context_menu: None,
            context_target: None,
            pending_press: None,
            dragging: None,
            dim_drag_origin: None,
            last_cursor_dip: (0.0, 0.0),
            taskbar_hovered: None,
            pending_tb_tooltip: None,
            pending_tb_press: None,
            pending_tb_overflow: None,
            taskbar_menu: None,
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

        // Do not expose the replacement until the original desktop is recoverable.
        if !trial {
            shell_native::hide_native_shell(taskbar_active, true).map_err(crate::shell_error)?;
        }
        // Show persistent Desktop window at the desktop layer and raise the Glass Taskbar.
        show_desktop_initial(app.desktop);
        if let Some(ref mut pair) = app.taskbar_pair {
            pair.set_visible(true);
            pair.raise_topmost();
        }

        if !trial && taskbar_active {
            if let Some(ref pair) = app.taskbar_pair {
                let strip = WorkAreaStrip::new(pair.show_hwnd(), WM_APPBAR);
                strip.set(&app.monitor, app.reserved_strip_px);
                app.work_area_strip = Some(strip);
                app.strip_updated_at = Some(Instant::now());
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
        self.remember_display();
        // Never block Explorer restoration or --quit on another dialog.
        if self.save_warned {
            if let Err(error) = self.layout.finish_unsaved(&self.board) {
                eprintln!("Could not preserve unsaved edits at exit: {error}");
            }
        }
    }

    fn motion(&self) -> Motion {
        self.board.settings.motion(self.appearance.reduced)
    }

    fn travel_history(&mut self, redo: bool) {
        let page = if redo {
            self.history.redo(&mut self.board)
        } else {
            self.history.undo(&mut self.board)
        };
        let Some(page) = page else {
            return;
        };
        self.open_folder = None;
        self.current_page = page;
        self.on_taskbar_leave();
        self.scene.set_hover(None, self.motion());
        self.save();
        self.refresh_windows();
        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn save(&mut self) {
        self.clear_navigation();
        self.history.record(&self.board, self.current_page);
        self.refresh_search();
        self.scene.update_tile_keys(&self.board);
        // A single notification per failed-save streak avoids repeated dialogs
        // when an edit gesture produces multiple saves.
        match self.layout.save(&self.board) {
            Ok(()) => {
                self.save_warned = false;
                self.remember_display();
            }
            Err(error) if !self.save_warned => {
                self.save_warned = true;
                let details = match self.layout.preserve_unsaved(&self.board) {
                    Ok(path) => format!("A copy of the current edits is in {}.", path.display()),
                    Err(reason) => format!(
                        "No recovery copy could be saved ({reason}). Your edits could be lost."
                    ),
                };
                crate::report_error(&format!(
                    "{}\n\n{details}\nSmoothDeck will retry on normal exit. Check board.json.unsaved.N for any later edits.",
                    layout_error(error).message()
                ));
            }
            Err(_) => {}
        }
    }

    fn search_active(&self) -> bool {
        !self.search_query.trim().is_empty()
            && self.drawer.is_none()
            && self.context_menu.is_none()
            && self.open_folder.is_none()
            && self.editing_folder_card.is_none()
            && self.dragging.is_none()
    }

    fn cancel_search_press(&mut self) {
        if matches!(
            self.pending_press.as_ref().map(|p| &p.kind),
            Some(PressKind::SearchItem { .. })
        ) {
            self.pending_press = None;
        }
    }

    fn move_search(&mut self, step: SearchMove) {
        if !self.search_active() {
            return;
        }
        self.cancel_search_press();
        let step = match (self.search_selected, step) {
            (None, SearchMove::Left | SearchMove::Up | SearchMove::Right | SearchMove::Down) => {
                SearchMove::First
            }
            _ => step,
        };
        let next = self.scene.layout.search_move(
            self.search_results.len(),
            self.search_selected.unwrap_or_default(),
            step,
        );
        if next != self.search_selected {
            self.search_selected = next;
            self.dirty = true;
        }
    }

    fn update_search(&mut self) {
        self.cancel_search_press();
        self.search_results =
            search_apps(&self.board, &self.catalog, &self.search_query, SEARCH_LIMIT);
        self.search_selected = (!self.search_results.is_empty()).then_some(0);
    }

    fn refresh_search(&mut self) {
        if self.search_query.trim().is_empty() {
            return;
        }
        let next = search_apps(&self.board, &self.catalog, &self.search_query, SEARCH_LIMIT);
        if next != self.search_results {
            self.cancel_search_press();
            self.search_selected =
                retained_selection(&self.search_results, self.search_selected, &next);
            self.search_results = next;
            self.dirty = true;
        }
    }

    fn refresh_windows(&mut self) {
        self.running_windows = self.tracker.enumerate(self.monitor.id, |hwnd| {
            self.taskbar_dirty |= self.icons.invalidate_window(hwnd);
        });
        self.icons
            .retain_windows(self.running_windows.iter().map(|w| w.hwnd));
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

    fn show_folder(&mut self, page: usize, slot: usize) {
        self.open_folder = Some((page, slot));
        self.folder_page = 0;
        self.folder_editing_title = false;
        self.dirty = true;
    }

    fn step_folder(&mut self, delta: isize) {
        if self.dragging.is_some() || self.pending_press.is_some() || self.folder_editing_title {
            return;
        }
        if let Some((p, s)) = self.open_folder {
            if let Some(folder) = get_folder(&self.board, p, s) {
                let page = self
                    .scene
                    .layout
                    .folder_page(folder.items.len(), self.folder_page);
                let next = page.step(delta);
                if next != page.index {
                    self.folder_page = next;
                    self.scene.set_hover(None, self.motion());
                    self.dirty = true;
                }
            }
        }
    }

    fn sync_scene(&mut self) {
        if let Some((p, s)) = self.open_folder {
            if let Some(folder) = get_folder(&self.board, p, s) {
                self.folder_page = self
                    .scene
                    .layout
                    .folder_page(folder.items.len(), self.folder_page)
                    .index;
            } else {
                self.open_folder = None;
                self.folder_editing_title = false;
            }
        }
        if self.current_page >= self.board.pages.len() {
            self.current_page = self.board.pages.len().saturating_sub(1);
        }
        let dragging_id = self.dragging.as_ref().map(|d| d.item_id.clone());
        let motion = self.motion();
        self.scene.sync_all(
            &self.board,
            &mut self.icons,
            self.dragging
                .as_ref()
                .map_or(self.current_page, |d| d.preview_page),
            self.edit_mode,
            &self.search_query,
            self.search_focused,
            &self.search_results,
            self.search_selected,
            self.open_folder,
            self.folder_page,
            self.editing_folder_card,
            self.folder_editing_title,
            &self.folder_title_draft,
            self.drawer.as_ref(),
            &mut self.drawer_scroll,
            &self.catalog,
            self.context_menu.as_ref(),
            dragging_id.as_deref(),
            motion,
        );
        let marker = self
            .dragging
            .as_ref()
            .and_then(|d| d.preview?.1)
            .or_else(|| self.focus_bounds());
        let shown = if let (Some(file), Some(view)) = (&self.cards, self.card_view) {
            self.scene.set_cards(file, view)
        } else {
            self.scene
                .set_overview(self.overview, &self.board, &mut self.icons)
        };
        if !shown {
            self.card_view = None;
            self.overview = None;
            self.overview_press = None;
        }
        self.scene.set_focus_bounds(
            marker.filter(|_| self.overview.is_none() && self.card_view.is_none()),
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
        self.dismiss_context();
        if self.desktop_mode == DesktopMode::Overlay {
            if focus_search && !self.search_focused {
                self.search_focused = true;
                self.dirty = true;
            }
            return;
        }
        self.cancel_drag();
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
        self.refresh_fullscreen_and_power();
        self.scene.animate_open(self.motion());
        self.taskbar_dirty = true;
        self.update_frame_timer();
    }

    fn exit_overlay(&mut self) {
        self.clear_navigation();
        if self.desktop_mode != DesktopMode::Overlay {
            return;
        }
        self.cancel_drag();
        self.dismiss_context();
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
        self.refresh_fullscreen_and_power();
        self.update_frame_timer();
    }

    fn toggle_overlay(&mut self) {
        match self.desktop_mode {
            DesktopMode::Overlay => self.exit_overlay(),
            DesktopMode::Desktop => {
                // The timer can be one frame behind a newly focused game.
                let live = win_tracker::is_monitor_fullscreen(
                    self.monitor.id,
                    win_tracker::foreground_hwnd(),
                );
                if can_open_overlay(self.session_locked, self.appbar_fullscreen, live) {
                    self.enter_overlay(false);
                }
            }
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
        let paused = self.background_policy.paused(
            self.session_locked,
            self.fullscreen_occluded || self.appbar_fullscreen,
        );
        self.scene.set_background_paused(paused);
    }

    fn reconcile_taskbar_enabled(&mut self) {
        let want = self.board.settings.taskbar_enabled;
        let have = self.taskbar_ui.is_some();
        if want == have {
            return;
        }
        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);

        if want {
            let stack = create_taskbar_stack(
                &self.scene.gfx(),
                &self.monitor,
                native_bar_px,
                self.board.settings.ui_scale,
                self.text_scale,
                self.appearance,
            );
            let (pair, ui, strip_px) = match stack {
                Ok(stack) => stack,
                Err(error) => {
                    self.board.settings.taskbar_enabled = false;
                    crate::report_error(&format!("Could not create Glass Taskbar. {error}"));
                    self.dirty = true;
                    return;
                }
            };
            if !self.trial {
                if let Err(error) = shell_native::hide_native_shell(true, true) {
                    self.board.settings.taskbar_enabled = false;
                    self.restore_and_quit();
                    crate::report_error(&crate::shell_error(error).message());
                    return;
                }
            }
            self.taskbar_pair = pair;
            self.taskbar_ui = ui;
            self.reserved_strip_px = strip_px;
            if let Some(ref mut p) = self.taskbar_pair {
                p.set_visible(true);
                p.raise_topmost();
                if !self.trial {
                    let strip = WorkAreaStrip::new(p.show_hwnd(), WM_APPBAR);
                    strip.set(&self.monitor, strip_px);
                    self.work_area_strip = Some(strip);
                    self.strip_updated_at = Some(Instant::now());
                }
            }
        } else {
            kill_timer(self.host, TIMER_TASKBAR_CLOCK);
            kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
            self.work_area_strip = None;
            // Release the AppBar while its owner HWND still exists.
            if !self.trial && !shell_native::restore_taskbar_only_async(Duration::from_secs(2)) {
                self.restore_and_quit();
                crate::report_error("Explorer taskbar recovery is pending. Close SmoothDeck and run smoothdeck.exe --restore.");
                return;
            }
            self.reserved_strip_px = 0;
            self.taskbar_ui = None;
            self.taskbar_menu = None;
            self.pending_tb_overflow = None;
            self.taskbar_pair = None;
            self.taskbar_hovered = None;
            self.pending_tb_tooltip = None;
            self.pending_tb_press = None;
            self.tb_pin_drag = None;
        }

        let active = self.taskbar_ui.is_some();
        let bottom_inset = compute_desktop_bottom_inset(
            active,
            self.text_scale,
            native_bar_px,
            &self.monitor,
            self.board.settings.ui_scale,
        );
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

    fn remember_display(&mut self) {
        if self.save_warned {
            return;
        }
        let (Some(views), Some(key)) = (&mut self.display_views, &self.display_key) else {
            return;
        };
        if let Err(error) = views.remember(key, &self.board, self.current_page) {
            eprintln!("Display views changed or unavailable, keeping layout only ({error})");
            self.display_views = None;
        }
    }

    fn switch_display(&mut self, key: Option<String>) {
        self.cancel_drag();
        self.commit_active_title_edit();
        self.remember_display();
        self.display_key = key;
        self.open_folder = None;
        self.drawer = None;
        self.dismiss_context();
        self.clear_navigation();
        // The selected app might stay at the same index but belong to a
        // different page. Do not carry pending interactions or history across.
        if let (Some(views), Some(key)) = (&self.display_views, &self.display_key) {
            if let Some(page) = views.restore(key, &mut self.board) {
                self.current_page = page;
            }
        }
        self.history = EditHistory::new(&self.board);
        self.save();
    }

    fn reconcile_monitor(&mut self, topology_event: bool) {
        let primary = monitor_primary();
        let Some(next) = primary.or_else(|| crate::win_util::monitor_for_window(self.desktop))
        else {
            return;
        };
        let changed = self.monitor.needs_relayout(&next, self.trial);
        // Re-enumerate on topology events even if Windows reused the same
        // HMONITOR and bounds. Keep expensive PnP enumeration off steady ticks.
        let switched =
            if topology_event || changed || (primary.is_some() && self.display_key.is_none()) {
                let key = primary.and_then(|m| crate::window::display_key(&m));
                if key != self.display_key {
                    self.switch_display(key);
                    true
                } else {
                    false
                }
            } else {
                false
            };
        if switched || changed || !crate::window::desktop_covers(self.desktop, &next) {
            self.appbar_fullscreen = false;
            self.rebuild_for_monitor(next);
            self.refresh_windows();
            self.refresh_fullscreen_and_power();
        } else {
            self.monitor.work = next.work;
        }
    }

    fn rebuild_for_monitor(&mut self, next_monitor: MonitorInfo) {
        self.clear_navigation();
        // In-flight drags and menu hit boxes are in the old monitor's DIP space.
        self.cancel_drag();
        self.on_taskbar_capture_lost();
        self.on_taskbar_leave();
        self.dismiss_context();
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        }
        self.close_taskbar_popovers();
        self.monitor = next_monitor;
        move_desktop(self.desktop, &self.monitor);

        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);
        let tb_active = self.taskbar_ui.is_some();
        let bottom_inset = compute_desktop_bottom_inset(
            tb_active,
            self.text_scale,
            native_bar_px,
            &self.monitor,
            self.board.settings.ui_scale,
        );

        let _ = self.scene.recover_devices();
        self.scene.resize(
            self.monitor,
            &self.board,
            self.appearance,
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
                self.appearance,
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
        let next_ts = self.theme.text_scale(text_scale_factor());
        let appearance = Appearance::current(self.board.settings.theme, &self.theme);
        let next_24h = system_uses_24h_clock();

        let ts_changed = (next_ts - self.text_scale).abs() > 0.005;
        let theme_changed = appearance != self.appearance;
        let clock_changed = next_24h != self.use_24h;

        if !ts_changed && !theme_changed && !clock_changed {
            return;
        }

        if ts_changed || theme_changed {
            self.dismiss_context();
            self.cancel_drag();
            self.close_taskbar_popovers();
        }

        self.text_scale = next_ts;
        self.appearance = appearance;
        self.use_24h = next_24h;

        let native_bar_px = native_taskbar_offset_px(self.trial, &self.monitor);
        let tb_active = self.taskbar_ui.is_some();
        let bottom_inset = compute_desktop_bottom_inset(
            tb_active,
            self.text_scale,
            native_bar_px,
            &self.monitor,
            self.board.settings.ui_scale,
        );

        if theme_changed {
            self.scene.apply_background(
                &self.board.background,
                self.board.settings.bg_quality,
                self.appearance,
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
                    self.appearance,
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
                ui.refresh_theme(self.appearance);
            }
        }

        self.dirty = true;
        self.taskbar_dirty = true;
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

    fn refresh_shell_surfaces(&mut self) {
        self.tray.refresh();
        if !self.trial {
            // TaskbarCreated can precede the desktop list view by several seconds.
            // Retry on the existing shell timer without recapturing native state.
            self.shell_followups_left = 8;
            shell_native::rehide_after_explorer_restart(self.taskbar_ui.is_some(), true);
        }
        if self.desktop_mode == DesktopMode::Desktop {
            sync_desktop_zorder(self.desktop);
            self.schedule_zorder_guard();
        }
    }

    fn handle_explorer_restarted(&mut self) {
        self.appbar_fullscreen = false;
        self.refresh_shell_surfaces();
        let tb_active = self.taskbar_ui.is_some();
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
        self.refresh_fullscreen_and_power();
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
        self.taskbar_menu = None;
        self.pending_tb_overflow = None;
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

    fn rescan_apps(&mut self) {
        // A catalog row may have the same index but a different target.
        self.cancel_drag();
        self.catalog = discover_installed_apps();
        self.refresh_search();
        self.dirty = true;
    }

    fn theme_action(&mut self, cmd: usize) {
        use crate::configuration::FileAction;
        let action = match cmd {
            CMD_THEME_IMPORT => {
                let Some(file) = open_file_dialog(
                    self.host,
                    "Import SmoothDeck theme",
                    &[("Themes", "*.json")],
                ) else {
                    return;
                };
                FileAction::Import(file)
            }
            CMD_THEME_EXPORT => {
                let Some(file) = crate::win_util::save_json_dialog(
                    self.host,
                    "Export to a new theme file",
                    "SmoothDeck.theme.json",
                ) else {
                    return;
                };
                FileAction::Export(file)
            }
            CMD_THEME_RESTORE => FileAction::Restore,
            CMD_THEME_RESET => FileAction::Reset,
            _ => return,
        };
        match crate::configuration::theme(crate::win_util::profile_dir(), &action) {
            Ok(theme) if !matches!(action, FileAction::Export(_)) => {
                self.theme = theme;
                self.handle_settings_change();
            }
            Ok(_) => {}
            Err(error) => crate::report_error(&format!("Theme operation failed. {error}")),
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
            CMD_RESCAN => self.rescan_apps(),
            CMD_STARTUP => {
                let next = !startup_enabled();
                set_startup(next);
                self.board.settings.launch_at_startup = next;
                self.save();
                self.dirty = true;
            }
            CMD_CARDS_SHOW | CMD_CARDS_INSTALL | CMD_CARDS_EXPORT | CMD_CARDS_REMOVE => {
                self.cards_command(cmd)
            }
            CMD_WORKSPACE_PREVIEW
            | CMD_WORKSPACE_CAPTURE
            | CMD_WORKSPACE_RESTORE
            | CMD_WORKSPACE_KEEP => self.workspace_action(cmd),
            CMD_THEME_IMPORT | CMD_THEME_EXPORT | CMD_THEME_RESTORE | CMD_THEME_RESET => {
                self.theme_action(cmd)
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
        self.clear_navigation();
        self.dismiss_context();
        if self.pending_press.is_some() || self.dragging.is_some() || self.dim_drag_origin.is_some()
        {
            self.cancel_drag();
        }
        self.commit_active_title_edit();
        self.scene.set_hover(None, self.motion());
        self.drawer = Some(mode);
        self.drawer_scroll = 0.0;
        self.dirty = true;
        self.taskbar_dirty = true;
    }

    fn change_background(&mut self, change: BackgroundChange<'_>) {
        let result = change_background(
            &mut self.board,
            &backgrounds_dir(),
            change,
            |cfg, quality| {
                self.scene.apply_background(cfg, quality, self.appearance);
                self.scene.bg.last_error.clone().map_or(Ok(()), Err)
            },
            |next| {
                self.layout
                    .save(next)
                    .map_err(|e| layout_error(e).message().to_string())
            },
        );
        self.dirty = true;
        if let Err(reason) = result {
            crate::report_error(&format!("The background change was not saved.\n\n{reason}"));
        } else {
            self.save_warned = false;
        }
    }

    fn set_background(&mut self, kind: BackgroundKind) {
        self.change_background(BackgroundChange::Activate(kind));
    }

    fn import_custom_bg(&mut self, source: &std::path::Path, kind: CustomBgType) {
        self.change_background(BackgroundChange::Import { source, kind });
    }

    fn step_catalog(&mut self, delta: isize) {
        if let Some(DrawerMode::AddApp { page }) = &mut self.drawer {
            let visible = self.scene.layout.catalog_page(self.catalog.len(), *page);
            let next = visible.page.step(delta);
            if next != *page {
                *page = next;
                self.dirty = true;
            }
        }
    }

    fn import_shortcuts(&mut self, paths: &[std::path::PathBuf]) {
        use windows::core::{w, HSTRING};
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};
        let report = import_paths(&self.board, paths);
        let summary = report.summary();
        let invalid = report.invalid > 0;
        self.add_desktop_apps(report.items);
        if let Some(mut message) = summary {
            if invalid {
                message.push_str("\n\nCheck that files and shortcut targets exist. Internet shortcuts require HTTP or HTTPS.");
            }
            if self.save_warned {
                message.push_str("\n\nYour current changes are not saved to the layout file.");
            }
            unsafe {
                let _ = MessageBoxW(
                    Some(crate::win_util::hwnd(self.desktop)),
                    &HSTRING::from(message),
                    w!("SmoothDeck • Import"),
                    MB_ICONINFORMATION,
                );
            }
        }
    }

    fn add_desktop_apps(&mut self, items: impl IntoIterator<Item = AppItem>) {
        let mut batch = items.into_iter().peekable();
        if batch.peek().is_none() {
            return;
        }
        self.commit_active_title_edit();
        if let Some((page, _)) = add_apps(&mut self.board, self.current_page, batch) {
            self.current_page = page;
            self.open_folder = None;
            self.search_focused = false;
            self.search_query.clear();
            self.update_search();
            self.save();
            self.dirty = true;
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
                    self.open_drawer(DrawerMode::AddApp { page: 0 });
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
            HitAction::StepSearch(delta) => self.move_search(SearchMove::Page(delta)),
            HitAction::SelectPage(p) => {
                if p < self.board.pages.len() {
                    self.current_page = p;
                    self.dirty = true;
                }
            }
            HitAction::SelectBg(kind) => self.set_background(kind),
            HitAction::SetBgQuality(q) => {
                if self.board.settings.bg_quality != q {
                    self.change_background(BackgroundChange::Quality(q));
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
            HitAction::DeleteCustomBg(id) => self.change_background(BackgroundChange::Remove(id)),
            HitAction::ToggleParallax => self.change_background(BackgroundChange::ToggleParallax),
            HitAction::AddCatalogApp(idx) => {
                if let Some(app) = self.catalog.get(idx).cloned() {
                    self.add_desktop_apps([app]);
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
                    self.import_shortcuts(&[path]);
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
                if let Err(error) = self.hotkey.register(hk) {
                    crate::report_error(&error);
                    return;
                }
                self.board.settings.hotkey = hk;
                self.tray
                    .set_tooltip(&format!("SmoothDeck ({})", format_hotkey(hk)));
                self.save();
                self.dirty = true;
            }
            HitAction::SetGrid(c, r) => {
                self.commit_active_title_edit();
                self.open_folder = None;
                self.current_page = change_grid(&mut self.board, self.current_page, c, r);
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
                self.handle_settings_change();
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
                self.reconcile_taskbar_enabled();
                self.save();
            }
            HitAction::ToggleTaskbarMagnify => {
                self.board.settings.taskbar_magnify = !self.board.settings.taskbar_magnify;
                self.save();
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::RestoreNativeShell => self.restore_and_quit(),
            HitAction::PickCustomIcon => {
                if !matches!(
                    self.drawer,
                    Some(DrawerMode::EditItem {
                        can_change_icon: true,
                        ..
                    })
                ) {
                    return;
                }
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
            HitAction::SaveItemEdit | HitAction::DeleteEditingItem => {
                let Some(DrawerMode::EditItem {
                    target,
                    name,
                    icon_path,
                    ..
                }) = &self.drawer
                else {
                    return;
                };
                let result = if action == HitAction::DeleteEditingItem {
                    target
                        .remove(&mut self.board)
                        .then_some(None)
                        .ok_or(EditError::Changed)
                } else {
                    target
                        .save(&mut self.board, name, icon_path.clone())
                        .map(Some)
                };
                match result {
                    Err(EditError::EmptyName) => {
                        crate::report_error("Enter a display name before saving.");
                        return;
                    }
                    Err(EditError::Changed) => {
                        crate::report_error("The selected entry changed or moved. Reopen the editor from the entry you want to change.");
                    }
                    Ok(updated) => {
                        if let Some(app) = updated.and_then(|loc| get_app(&self.board, loc)) {
                            self.icons.invalidate(app);
                        }
                        self.save();
                        self.refresh_windows();
                    }
                }
                self.drawer = None;
                self.dirty = true;
                self.taskbar_dirty = true;
            }
            HitAction::FocusItemName => {}
            HitAction::StepCatalog(delta) => self.step_catalog(delta),
            HitAction::StepFolder(delta) => self.step_folder(delta),
            HitAction::FolderTitleEdit => {
                if self.folder_editing_title {
                    return;
                }
                if let Some((fp, fs)) = self.open_folder {
                    if let Some(f) = get_folder(&self.board, fp, fs) {
                        self.folder_title_draft = f.name.clone();
                        self.folder_editing_title = true;
                        self.dirty = true;
                    }
                }
            }
        }
    }

    fn dismiss_context(&mut self) {
        self.context_target = None;
        if self.context_menu.take().is_some() {
            self.dirty = true;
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
                    self.show_folder(page, slot);
                }
            }
            ContextCmd::EditItem => {
                if let Some(editor) = target.and_then(|loc| DrawerMode::edit(&self.board, loc)) {
                    self.open_drawer(editor);
                }
            }
            ContextCmd::SetFolderSize(sz) => {
                if let Some(ItemLocation::PageSlot { page, slot }) = target {
                    self.resize_folder_card(page, slot, sz);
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
            ContextCmd::RescanApps => self.rescan_apps(),
        }
        self.dirty = true;
    }

    fn resize_folder_card(&mut self, page: usize, slot: usize, size: FolderSize) {
        if let Some((new_page, new_slot)) = resize_folder(&mut self.board, page, slot, size) {
            self.current_page = new_page;
            if self.open_folder == Some((page, slot)) {
                self.open_folder = Some((new_page, new_slot));
            }
            self.save();
            self.dirty = true;
        }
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

        self.context_menu = Some(self.scene.context_menu(at_dip, items));
        self.dirty = true;
    }

    fn launch_and_maybe_demote(&mut self, app: &AppItem) {
        launch_app(self.desktop, &app.target, false);
        if self.desktop_mode == DesktopMode::Overlay && self.board.settings.close_on_launch {
            self.exit_overlay();
        }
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
}

fn native_taskbar_offset_px(trial: bool, monitor: &MonitorInfo) -> i32 {
    if !trial {
        return 0;
    }
    (monitor.y + monitor.h - monitor.work.3).max(0)
}

fn taskbar_monitor_info(monitor: &MonitorInfo, native_bar_px: i32) -> MonitorInfo {
    MonitorInfo {
        h: monitor.taskbar_height(native_bar_px),
        ..*monitor
    }
}

fn compute_desktop_bottom_inset(
    taskbar_active: bool,
    text_scale: f32,
    native_bar_px: i32,
    monitor: &MonitorInfo,
    ui_scale: f32,
) -> f32 {
    // Add the reservations in physical pixels before converting back to
    // desktop DIPs. Trial mode can use two distinct effective scales.
    let glass_px = if taskbar_active {
        let bar = taskbar_monitor_info(monitor, native_bar_px);
        (reserved_bottom_dip(text_scale) * bar.effective_scale(ui_scale)).ceil()
    } else {
        0.
    };
    (native_bar_px.max(0) as f32 + glass_px) / monitor.effective_scale(ui_scale)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn create_taskbar_stack(
    gfx: &std::rc::Rc<smooth_compose::Gfx>,
    monitor: &MonitorInfo,
    native_bar_px: i32,
    ui_scale: f32,
    text_scale: f32,
    appearance: Appearance,
) -> windows::core::Result<(Option<TaskbarWindowPair>, Option<TaskbarUi>, i32)> {
    let pair = TaskbarWindowPair::new(monitor, native_bar_px)?;
    let tb_mon = taskbar_monitor_info(monitor, native_bar_px);
    let ui = TaskbarUi::new(
        gfx.clone(),
        pair.show_hwnd(),
        tb_mon,
        ui_scale,
        text_scale,
        appearance,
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

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};
    use deck_core::taskbar::{compute_taskbar_layout, ClockMetrics};

    #[test]
    fn trial_inset_reserves_physical_pixels_even_on_a_short_taskbar_surface() {
        for (w, h, native) in [
            (480, 400, 64),
            (800, 480, 56),
            (1280, 720, 96),
            (1920, 1080, 0),
            (3840, 2160, 120),
        ] {
            let monitor = MonitorInfo {
                id: 1,
                x: -w,
                y: -h,
                w,
                h,
                work: (-w, -h, 0, -native),
                scale: 2.25,
            };
            let text_scale = 2.25;
            assert_eq!(native_taskbar_offset_px(true, &monitor), native);
            assert_eq!(native_taskbar_offset_px(false, &monitor), 0);
            let surface = taskbar_monitor_info(&monitor, native);
            for ui in [0.75, 1., 1.5] {
                let desktop_scale = monitor.effective_scale(ui);
                let bar_scale = surface.effective_scale(ui);
                let (dw, dh) = monitor.dip_size_with_ui(ui);
                let (bw, bh) = surface.dip_size_with_ui(ui);
                let bar = compute_taskbar_layout(
                    bw,
                    bh,
                    text_scale,
                    &[],
                    ClockMetrics::estimated(text_scale, 10, 8),
                );
                assert!((bar.screen_h * bar_scale + native as f32 - h as f32).abs() < 0.01);
                assert!(bar.right_island.right() * bar_scale <= w as f32 + 0.01);
                let inset = compute_desktop_bottom_inset(true, text_scale, native, &monitor, ui);
                let actual = native as f32 + bar.reserved_bottom * bar_scale;
                assert!((inset * desktop_scale - actual).abs() <= 1.);
                let desktop = ScreenLayout::compute_with_options(
                    dw,
                    dh,
                    ScreenLayoutOptions {
                        show_dock: false,
                        bottom_inset: inset,
                        text_scale,
                        page_count: 2,
                        ..Default::default()
                    },
                );
                for r in [
                    desktop.grid_bounds,
                    desktop.drawer_rect,
                    desktop.dots_pill,
                    desktop.search_grid_bounds,
                    desktop.folder_modal_rect(100),
                ] {
                    assert!(
                        r.bottom() * desktop_scale <= h as f32 - actual + 0.5,
                        "{w}x{h} reserved={actual}, rect={r:?}, scale={desktop_scale}"
                    );
                }
            }
        }
    }

    #[test]
    fn edit_drawer_keeps_the_original_entry_after_a_taskbar_reorder() {
        let mut board = Board::default();
        for key in ["A", "B"] {
            board.dock.push(AppItem {
                id: "duplicate".into(),
                name: "Same".into(),
                target: deck_core::AppTarget::ShellApp { aumid: key.into() },
                icon_path: Some("custom.ico".into()),
                accent_hex: None,
            });
        }
        let loc = ItemLocation::Dock { index: 0 };
        let mut editor = DrawerMode::edit(&board, loc).unwrap();
        let DrawerMode::EditItem {
            target,
            name,
            icon_path,
            can_change_icon,
            ..
        } = &mut editor
        else {
            panic!("wrong drawer")
        };
        assert!(*can_change_icon);
        assert_eq!(name, "Same");
        assert_eq!(icon_path.as_deref(), Some("custom.ico"));
        *name = "Changed".into();
        *icon_path = Some("new.png".into());
        board.dock.swap(0, 1);
        let before = board.clone();
        assert_eq!(
            target.save(&mut board, name, icon_path.clone()),
            Err(EditError::Changed)
        );
        assert!(!target.remove(&mut board));
        assert_eq!(board, before);
        assert!(DrawerMode::edit(&board, ItemLocation::Dock { index: 2 }).is_none());
    }

    #[test]
    fn result_refresh_follows_launch_target_instead_of_index_id_or_display_name() {
        let app = |args: &str| AppItem {
            id: "same".into(),
            name: "Editor".into(),
            target: deck_core::AppTarget::Executable {
                path: r"C:\editor.exe".into(),
                args: args.into(),
                workdir: String::new(),
            },
            icon_path: None,
            accent_hex: None,
        };
        let mut board = Board {
            dock: vec![app("A"), app("a")],
            ..Board::default()
        };
        let catalog = [app("B"), app("A")];
        let query = |b: &Board| search_apps(b, &catalog, "edit", 24);
        let initial = query(&board);
        board.dock.remove(0);
        let unpinned = query(&board);
        assert_eq!(initial.len(), unpinned.len());
        assert_eq!(retained_selection(&initial, Some(0), &unpinned), Some(2));
        assert_eq!(retained_selection(&initial, Some(1), &unpinned), Some(0));
        board.dock.clear();
        let after = query(&board);
        assert!(!after.is_empty());
        assert_eq!(retained_selection(&unpinned, Some(0), &after), None);
        assert_eq!(retained_selection(&unpinned, None, &after), None);
        assert_eq!(retained_selection(&unpinned, Some(99), &after), None);
        assert_eq!(retained_selection(&after, Some(0), &[]), None);
    }
}

#[cfg(test)]
mod overlay_guard_tests {
    use super::*;
    #[test]
    fn hotkey_cannot_promote_the_desktop_over_a_game_or_locked_session() {
        for locked in [true, false] {
            for appbar in [true, false] {
                for live in [true, false] {
                    assert_eq!(
                        can_open_overlay(locked, appbar, live),
                        !locked && !appbar && !live
                    );
                }
            }
        }
    }
}
