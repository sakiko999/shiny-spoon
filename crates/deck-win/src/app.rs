use crate::apps::{discover_installed_apps, launch_app, resolve_dropped_path};
use crate::hotkey::HotkeyManager;
use crate::icons::IconStore;
use crate::scene::{ContextCmd, ContextMenuState, DrawerMode, HitAction, Scene};
use crate::tray::{
    TrayIcon, CMD_BG_AURORA, CMD_BG_CRYSTAL, CMD_BG_CYBER, CMD_BG_GLASS, CMD_BG_LIVE,
    CMD_BG_NEBULA, CMD_BG_STUDIO, CMD_EDIT, CMD_QUIT, CMD_RESCAN, CMD_SETTINGS, CMD_STARTUP,
    CMD_TOGGLE,
};
use crate::win_util::{
    board_path, copy_to_backgrounds, monitor_for_window, monitor_under_cursor, open_file_dialog,
    reduced_motion, set_startup, startup_enabled, system_dark_theme, MonitorInfo,
};
use crate::window::{
    create_host_window, create_overlay_window, kill_timer, move_overlay, next_event, set_timer,
    show_overlay, MouseBtn, WinEvent, TIMER_EDGE_FLIP, TIMER_FRAME, TIMER_HIDE, TIMER_LONG_PRESS,
};
use deck_core::edit::*;
use deck_core::layout::{pack_page_slots, resolve_drag_intent, DragIntent};
use deck_core::model::*;
use deck_core::search::{search_apps, SearchResult};
use deck_core::store::{format_hotkey, load_board, save_board};
use smooth_motion::Motion;
use smooth_shapes::rect;
use std::path::PathBuf;
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG};

struct DragState {
    from: ItemLocation,
    item_id: String,
    is_folder: bool,
    last_x: f32,
    last_time: Instant,
    edge_dir: i32,
}

enum PressKind {
    Item { loc: ItemLocation, item_id: String, on_delete_badge: bool },
    FolderHeader { page: usize, slot: usize, on_delete: bool, on_resize: bool },
    FolderOverflow { page: usize, slot: usize },
    SearchItem { idx: usize },
}

struct PendingPress {
    kind: PressKind,
    start_dip: (f32, f32),
}

pub struct App {
    host: isize,
    overlay: isize,
    monitor: MonitorInfo,
    scene: Scene,
    tray: TrayIcon,
    hotkey: HotkeyManager,
    icons: IconStore,
    board: Board,
    catalog: Vec<AppItem>,

    visible: bool,
    closing: bool,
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
    dirty: bool,
    should_quit: bool,
}

impl App {
    pub fn new() -> windows::core::Result<Self> {
        let host = create_host_window()?;
        let monitor = monitor_under_cursor();
        let overlay = create_overlay_window(&monitor)?;

        let mut board = load_board(&board_path());
        let catalog = discover_installed_apps();
        populate_initial_board(&mut board, catalog.clone());
        let _ = save_board(&board_path(), &board);

        let dark = effective_dark(&board.settings);
        let scene = Scene::new(overlay, monitor, dark, &board)?;
        let icons = IconStore::new(host);

        let mut hotkey = HotkeyManager::new(host);
        let _ = hotkey.register(board.settings.hotkey);

        let tip = format!("SmoothDeck ({})", format_hotkey(board.settings.hotkey));
        let tray = TrayIcon::new(host, &tip);

        let mut app = Self {
            host,
            overlay,
            monitor,
            scene,
            tray,
            hotkey,
            icons,
            board,
            catalog,
            visible: false,
            closing: false,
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
            dirty: true,
            should_quit: false,
        };
        app.sync_scene();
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
            if self.dirty && self.visible {
                self.dirty = false;
                self.sync_scene();
            }
        }
        self.hotkey.unregister();
        kill_timer(self.host, TIMER_FRAME);
        kill_timer(self.host, TIMER_HIDE);
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);
    }

    fn motion(&self) -> Motion {
        self.board.settings.motion(reduced_motion())
    }

    fn save(&self) {
        let _ = save_board(&board_path(), &self.board);
    }

    fn update_search(&mut self) {
        self.search_results = search_apps(&self.board, &self.catalog, &self.search_query, 24);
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

    fn show(&mut self) {
        kill_timer(self.host, TIMER_HIDE);
        self.closing = false;

        let m = monitor_under_cursor();
        if m != self.monitor {
            self.monitor = m;
            move_overlay(self.overlay, &m);
            let dark = effective_dark(&self.board.settings);
            self.scene.resize(m, &self.board, dark);
        }

        self.visible = true;
        self.dirty = false;
        show_overlay(self.overlay, true);
        self.sync_scene();
        let motion = self.motion();
        self.scene.animate_open(motion);
        self.update_frame_timer();
    }

    fn hide(&mut self) {
        if !self.visible || self.closing {
            return;
        }
        self.cancel_drag();
        self.context_menu = None;
        self.commit_active_title_edit();
        self.closing = true;
        kill_timer(self.host, TIMER_FRAME);
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);
        let d = self.scene.animate_close(self.motion());
        set_timer(self.host, TIMER_HIDE, d.as_millis().max(110) as u32);
    }

    fn finish_hide(&mut self) {
        kill_timer(self.host, TIMER_HIDE);
        self.closing = false;
        self.visible = false;
        self.scene.bg.set_visible(false);
        show_overlay(self.overlay, false);
        self.scene.gfx.trim();
    }

    fn toggle(&mut self) {
        if self.visible && !self.closing {
            self.hide();
        } else {
            self.show();
        }
    }

    /// UI timer runs ONLY while ephemeral bloom FX or pop-out glass ticks remain.
    /// Background shaders run on their own VSync-paced GPU thread!
    fn update_frame_timer(&self) {
        if self.visible && !self.closing && self.scene.has_pending_fx() {
            set_timer(self.host, TIMER_FRAME, 16);
        } else {
            kill_timer(self.host, TIMER_FRAME);
        }
    }

    fn handle_event(&mut self, ev: WinEvent) {
        match ev {
            WinEvent::Hotkey | WinEvent::ToggleRequest | WinEvent::TrayLeftClick => self.toggle(),
            WinEvent::TrayRightClick => {
                self.tray
                    .show_menu(&self.board.background.active, startup_enabled());
            }
            WinEvent::MenuCommand(cmd) => self.handle_tray_cmd(cmd),
            WinEvent::IconsReady => {
                if self.icons.poll() {
                    self.dirty = true;
                }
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
            WinEvent::Timer(id) => self.on_timer(id),
            WinEvent::DpiChanged | WinEvent::DisplayChanged => {
                let m = monitor_for_window(self.overlay);
                if m != self.monitor {
                    self.monitor = m;
                    let dark = effective_dark(&self.board.settings);
                    self.scene.resize(m, &self.board, dark);
                    self.dirty = true;
                }
            }
            WinEvent::Quit => self.should_quit = true,
        }
    }

    fn handle_tray_cmd(&mut self, cmd: usize) {
        match cmd {
            CMD_TOGGLE => self.toggle(),
            CMD_EDIT => {
                self.edit_mode = true;
                if !self.visible {
                    self.show();
                } else {
                    self.dirty = true;
                }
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
                if !self.visible {
                    self.show();
                }
            }
            CMD_BG_GLASS => self.set_background(BackgroundKind::FrostedGlass),
            CMD_BG_LIVE => self.set_background(BackgroundKind::LiveDesktopBlur),
            CMD_BG_AURORA => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk)),
            CMD_BG_NEBULA => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::LiquidNebula)),
            CMD_BG_CYBER => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CyberGrid3D)),
            CMD_BG_CRYSTAL => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CrystalWarp3D)),
            CMD_BG_STUDIO => {
                self.open_drawer(DrawerMode::BackgroundStudio);
                if !self.visible {
                    self.show();
                }
            }
            CMD_QUIT => self.should_quit = true,
            _ => {}
        }
    }

    fn open_drawer(&mut self, mode: DrawerMode) {
        self.drawer = Some(mode);
        self.drawer_scroll = 0.0;
        self.dirty = true;
    }

    fn set_background(&mut self, kind: BackgroundKind) {
        self.board.background.active = kind;
        self.save();
        let dark = effective_dark(&self.board.settings);
        self.scene
            .apply_background(&self.board.background, self.board.settings.bg_quality, dark);
        self.dirty = true;
    }

    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scene.scale, y as f32 / self.scene.scale)
    }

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
                    PressKind::Item { loc, on_delete_badge: false, .. } => Some(loc),
                    PressKind::FolderHeader { page, slot, on_delete: false, on_resize: false } => {
                        Some(ItemLocation::PageSlot { page, slot })
                    }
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
            let dt = now.saturating_duration_since(d.last_time).as_secs_f32().max(0.004);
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
                DragIntent::MergeIntoSlot { page, slot } | DragIntent::InsertIntoFolder { page, slot } => {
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

        // Update hover scale feedback (pure compositor animation, no D2D repaint!)
        let hover_id = match self.hit_test_board((dx, dy)) {
            Some(HitTarget::Item { item_id, .. }) => Some(item_id),
            _ => None,
        };
        self.scene.set_hover(hover_id, m);
    }

    fn on_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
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
                            ("Smart Group into Folders".into(), ContextCmd::SmartGroupFolders, false),
                            (
                                if self.edit_mode { "Exit Edit Mode".into() } else { "Edit Layout".into() },
                                ContextCmd::ToggleEditMode,
                                false,
                            ),
                            ("New Page".into(), ContextCmd::NewPage, false),
                            ("Background Studio...".into(), ContextCmd::OpenBgStudio, false),
                            ("Rescan Installed Apps".into(), ContextCmd::RescanApps, false),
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
            self.scene.spawn_bloom(rect(dx - 28.0, dy - 28.0, 56.0, 56.0), 28.0, (dx, dy), motion);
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

        // If user clicked outside an active inline card title edit, commit it.
        if self.editing_folder_card.is_some() {
            self.commit_active_title_edit();
            self.dirty = true;
        }

        // Board / Dock / Folder Card hit testing
        if let Some(target) = self.hit_test_board((dx, dy)) {
            match target {
                HitTarget::Item { loc, item_id, on_delete_badge } => {
                    self.scene.set_pressed(&item_id, true, motion);
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::Item { loc, item_id, on_delete_badge },
                        start_dip: (dx, dy),
                    });
                    if !self.edit_mode && !on_delete_badge {
                        set_timer(self.host, TIMER_LONG_PRESS, 450);
                    }
                }
                HitTarget::FolderHeader { page, slot, on_delete, on_resize } => {
                    self.pending_press = Some(PendingPress {
                        kind: PressKind::FolderHeader { page, slot, on_delete, on_resize },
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
                    // Clicking empty space inside a folder card lets user drag the card in edit mode,
                    // otherwise does nothing (never exits SmoothDeck!).
                    if self.edit_mode {
                        self.pending_press = Some(PendingPress {
                            kind: PressKind::FolderHeader { page, slot, on_delete: false, on_resize: false },
                            start_dip: (dx, dy),
                        });
                    }
                }
            }
            return;
        }

        // Clicking empty background ONLY dismisses an open drawer (never exits SmoothDeck!).
        if self.drawer.is_some() {
            self.drawer = None;
            self.dirty = true;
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
                    self.launch_and_maybe_hide(&res.item);
                }
            }
            PressKind::FolderOverflow { page, slot } => {
                self.open_folder = Some((page, slot));
                self.folder_editing_title = false;
                self.dirty = true;
            }
            PressKind::FolderHeader { page, slot, on_delete, on_resize } => {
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
            PressKind::Item { loc, item_id, on_delete_badge } => {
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
                    self.dirty = true;
                    return;
                }
                if self.edit_mode {
                    return;
                }
                match loc {
                    ItemLocation::PageSlot { page, slot } => {
                        match self.board.pages.get(page).and_then(|p| p.slots.get(slot)).cloned() {
                            Some(Slot::Folder(_)) => {
                                self.open_folder = Some((page, slot));
                                self.folder_editing_title = false;
                                self.dirty = true;
                            }
                            Some(Slot::App(app)) => {
                                self.scene.trigger_hop(&app.id, motion);
                                self.launch_and_maybe_hide(&app);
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
                            self.launch_and_maybe_hide(&app);
                        }
                    }
                    ItemLocation::Dock { index } => {
                        if let Some(app) = self.board.dock.get(index).cloned() {
                            self.scene.trigger_hop(&app.id, motion);
                            self.launch_and_maybe_hide(&app);
                        }
                    }
                }
            }
        }
    }

    fn begin_drag(&mut self, loc: ItemLocation, cursor_dip: (f32, f32)) {
        let Some(slot) = self.slot_copy_at(loc) else { return };
        let item_id = slot.id().to_string();
        let is_folder = slot.is_folder();
        let half = self.scene.layout.icon_size * 0.5;
        let motion = self.motion();
        self.scene.start_drag_visual(&slot, &mut self.icons, (half, half), motion);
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
                changed = move_to_dock(&mut self.board, drag.from, index);
            }
            DragIntent::ReorderInPage { page, index } => match drag.from {
                ItemLocation::PageSlot { page: fp, slot: fs } => {
                    changed = move_slot(&mut self.board, fp, fs, page, index);
                }
                ItemLocation::Dock { index: di } => {
                    changed = move_from_dock(&mut self.board, di, page, index);
                }
                ItemLocation::FolderItem { page: fp, folder, item } => {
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
                if let ItemLocation::FolderItem { page: fp, folder, item } = drag.from {
                    changed = extract_from_folder(&mut self.board, fp, folder, item, page, index);
                    self.open_folder = None;
                }
            }
            DragIntent::EdgePageFlip { .. } => {}
        }

        if changed {
            self.save();
            self.scene.trigger_bounce(&drag.item_id, motion);
        }
        self.dirty = true;
    }

    fn on_wheel(&mut self, delta: i32, _horizontal: bool) {
        // Scroll inside right drawer when cursor is over it.
        if self.drawer.is_some() && self.scene.layout.drawer_rect.contains(self.last_cursor_dip.0, self.last_cursor_dip.1) {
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
                if self.context_menu.is_some() {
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
                } else if self.open_folder.is_some() {
                    self.open_folder = None;
                } else if self.edit_mode {
                    self.edit_mode = false;
                } else {
                    self.hide();
                    return;
                }
                self.dirty = true;
            }
            // VK_F2
            0x71 => {
                self.edit_mode = !self.edit_mode;
                self.dirty = true;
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
                        self.launch_and_maybe_hide(&res.item);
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
                self.scene.gc_fx(Instant::now());
                self.update_frame_timer();
            }
            TIMER_HIDE => self.finish_hide(),
            TIMER_LONG_PRESS => {
                kill_timer(self.host, TIMER_LONG_PRESS);
                if let Some(ref p) = self.pending_press {
                    if let PressKind::Item { loc, .. } = p.kind {
                        self.edit_mode = true;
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
            _ => {}
        }
    }

    fn execute_action(&mut self, action: HitAction) {
        match action {
            HitAction::ToggleEdit => {
                self.edit_mode = !self.edit_mode;
                self.commit_active_title_edit();
                self.dirty = true;
            }
            HitAction::OpenAddDrawer => {
                if matches!(self.drawer, Some(DrawerMode::AddApp { .. })) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::AddApp { filter: String::new(), scroll: 0 });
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
            }
            HitAction::OpenSettingsDrawer => {
                if matches!(self.drawer, Some(DrawerMode::Settings)) {
                    self.drawer = None;
                } else {
                    self.open_drawer(DrawerMode::Settings);
                }
                self.dirty = true;
            }
            HitAction::CloseOverlay => self.hide(),
            HitAction::CloseDrawer => {
                self.drawer = None;
                self.dirty = true;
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
                    let dark = effective_dark(&self.board.settings);
                    self.scene.apply_background(&self.board.background, q, dark);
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
                if let Some(src) = open_file_dialog(self.overlay, "Choose Background File", filters) {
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
                let dark = effective_dark(&self.board.settings);
                self.scene
                    .apply_background(&self.board.background, self.board.settings.bg_quality, dark);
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
                    self.overlay,
                    "Add Application or Shortcut",
                    &[("Applications & Shortcuts", "*.exe;*.lnk;*.url;*.bat;*.cmd"), ("All Files", "*.*")],
                ) {
                    if let Some(item) = resolve_dropped_path(&path) {
                        add_app(&mut self.board, self.current_page, item);
                        self.save();
                        self.dirty = true;
                    }
                }
            }
            HitAction::NewFolderCard => {
                let (fp, _) = create_empty_folder(&mut self.board, self.current_page, "New Folder", FolderSize::Medium);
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
                    self.tray.set_tooltip(&format!("SmoothDeck ({})", format_hotkey(hk)));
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
                let dark = effective_dark(&self.board.settings);
                self.scene.resize(self.monitor, &self.board, dark);
                self.dirty = true;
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
                let dark = effective_dark(&self.board.settings);
                self.scene.apply_background(&self.board.background, self.board.settings.bg_quality, dark);
                self.dirty = true;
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
            HitAction::PickCustomIcon => {
                if let Some(p) = open_file_dialog(
                    self.overlay,
                    "Choose Custom Icon",
                    &[("Images & Icons", "*.png;*.ico;*.jpg;*.jpeg;*.webp")],
                ) {
                    if let Some(DrawerMode::EditItem { ref mut icon_path, .. }) = self.drawer {
                        *icon_path = Some(p.to_string_lossy().to_string());
                    }
                    self.dirty = true;
                }
            }
            HitAction::SaveItemEdit => {
                if let Some(DrawerMode::EditItem { loc, name, icon_path, .. }) = self.drawer.take() {
                    rename_item(&mut self.board, loc, &name);
                    match loc {
                        ItemLocation::PageSlot { page, slot } => {
                            if let Some(Slot::App(a)) = self.board.pages.get_mut(page).and_then(|p| p.slots.get_mut(slot)) {
                                a.icon_path = icon_path;
                                self.icons.invalidate(a);
                            }
                        }
                        ItemLocation::FolderItem { page, folder, item } => {
                            if let Some(Slot::Folder(f)) = self.board.pages.get_mut(page).and_then(|p| p.slots.get_mut(folder)) {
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
                }
                self.dirty = true;
            }
            HitAction::DeleteEditingItem => {
                if let Some(DrawerMode::EditItem { loc, .. }) = self.drawer.take() {
                    remove_item(&mut self.board, loc);
                    self.save();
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
                        self.launch_and_maybe_hide(&app);
                    }
                }
            }
            ContextCmd::OpenAdmin => {
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        launch_app(self.overlay, &app.target, true);
                        if self.board.settings.close_on_launch {
                            self.hide();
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
                                target_summary: format!("Folder ({}, {} items)", f.size.label(), f.items.len()),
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
                let (fp, _) = create_empty_folder(&mut self.board, self.current_page, "New Folder", FolderSize::Medium);
                self.current_page = fp;
                self.save();
            }
            ContextCmd::SmartGroupFolders => {
                regroup_board_into_folders(&mut self.board);
                self.current_page = 0;
                self.open_folder = None;
                self.save();
            }
            ContextCmd::ToggleEditMode => self.edit_mode = !self.edit_mode,
            ContextCmd::RemoveItem => {
                if let Some(loc) = target {
                    remove_item(&mut self.board, loc);
                    self.save();
                }
            }
            ContextCmd::MoveToDock => {
                if let Some(loc) = target {
                    let dock_len = self.board.dock.len();
                    move_to_dock(&mut self.board, loc, dock_len);
                    self.save();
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
            ItemLocation::PageSlot { page, slot } => get_folder(&self.board, page, slot).map(|f| f.size),
            _ => None,
        };
        let in_dock = matches!(loc, ItemLocation::Dock { .. });
        let mut items = Vec::new();
        if let Some(cur_size) = folder_opt {
            items.push(("Open Full View".into(), ContextCmd::OpenFolderModal, false));
            items.push(("Rename Folder...".into(), ContextCmd::EditItem, false));
            for sz in FolderSize::ALL {
                let prefix = if sz == cur_size { "● " } else { "   " };
                items.push((format!("{prefix}Size: {}", sz.label()), ContextCmd::SetFolderSize(sz), false));
            }
            items.push((
                if self.edit_mode { "Exit Edit Mode".into() } else { "Edit Layout".into() },
                ContextCmd::ToggleEditMode,
                false,
            ));
            items.push(("Remove Folder".into(), ContextCmd::RemoveItem, true));
        } else {
            items.push(("Open".into(), ContextCmd::Open, false));
            items.push(("Run as Administrator".into(), ContextCmd::OpenAdmin, false));
            items.push(("Edit Entry...".into(), ContextCmd::EditItem, false));
            if !in_dock {
                items.push(("Pin to Dock".into(), ContextCmd::MoveToDock, false));
            }
            items.push((
                if self.edit_mode { "Exit Edit Mode".into() } else { "Edit Layout".into() },
                ContextCmd::ToggleEditMode,
                false,
            ));
            items.push(("Remove".into(), ContextCmd::RemoveItem, true));
        }

        self.context_menu = Some(ContextMenuState { origin_dip: at_dip, items });
        self.dirty = true;
    }

    fn launch_and_maybe_hide(&mut self, app: &AppItem) {
        launch_app(self.overlay, &app.target, false);
        if self.board.settings.close_on_launch {
            self.hide();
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
                        let icon_r = rect(r.cx() - l.icon_size * 0.5, r.y + 6.0, l.icon_size, l.icon_size);
                        let del_hit = (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 12.0;
                        return Some(HitTarget::Item {
                            loc: ItemLocation::FolderItem { page: fp, folder: fs, item: i },
                            item_id: item.id.clone(),
                            on_delete_badge: del_hit,
                        });
                    }
                }
            }
            return None;
        }

        // Dock items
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

        // Current page Bento-packed slots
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
                            let resize_hit = self.edit_mode && pt.0 >= card.right() - 68.0;
                            return Some(HitTarget::FolderHeader {
                                page: self.current_page,
                                slot: p.slot_idx,
                                on_delete: del_hit,
                                on_resize: resize_hit,
                            });
                        }

                        // Direct inner child tiles!
                        let cap = folder.size.direct_capacity();
                        let has_overflow = folder.items.len() > cap;
                        let direct_count = if has_overflow { cap.saturating_sub(1) } else { folder.items.len() };
                        for idx in 0..direct_count {
                            let tr = l.card_inner_tile_rect(card, folder.size, idx);
                            if tr.contains(pt.0, pt.1) {
                                let icon_sz = l.card_inner_icon_size(card, folder.size);
                                let ix = tr.cx() - icon_sz * 0.5;
                                let iy = if tr.h >= 54.0 { tr.y + 4.0 } else { tr.cy() - icon_sz * 0.5 };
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
                            let del_hit = (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 12.0;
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
    Item { loc: ItemLocation, item_id: String, on_delete_badge: bool },
    FolderHeader { page: usize, slot: usize, on_delete: bool, on_resize: bool },
    FolderOverflow { page: usize, slot: usize },
    FolderEmpty { page: usize, slot: usize },
}

fn effective_dark(settings: &Settings) -> bool {
    match settings.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark_theme(),
    }
}
