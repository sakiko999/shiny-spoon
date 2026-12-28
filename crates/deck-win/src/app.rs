use crate::apps::{discover_installed_apps, launch_app, resolve_dropped_path};
use crate::hotkey::HotkeyManager;
use crate::icons::IconStore;
use crate::scene::{ContextCmd, ContextMenuState, DrawerMode, HitAction, Scene};
use crate::tray::{
    TrayIcon, CMD_BG_AURORA, CMD_BG_CRYSTAL, CMD_BG_CYBER, CMD_BG_LIVE, CMD_BG_NEBULA,
    CMD_BG_STUDIO, CMD_EDIT, CMD_QUIT, CMD_RESCAN, CMD_SETTINGS, CMD_STARTUP, CMD_TOGGLE,
};
use crate::win_util::{
    board_path, copy_to_backgrounds, monitor_under_cursor, open_file_dialog, reduced_motion,
    set_startup, startup_enabled, system_dark_theme, MonitorInfo,
};
use crate::window::{
    create_host_window, create_overlay_window, kill_timer, move_overlay, next_event, set_timer,
    show_overlay, MouseBtn, WinEvent, TIMER_EDGE_FLIP, TIMER_FRAME, TIMER_HIDE, TIMER_LONG_PRESS,
};
use deck_core::edit::*;
use deck_core::layout::{resolve_drag_intent, DragIntent};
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
    preview_slot: Option<(usize, usize)>,
}

struct PendingPress {
    loc: Option<ItemLocation>,
    item_id: Option<String>,
    start_dip: (f32, f32),
    on_delete_badge: bool,
    search_idx: Option<usize>,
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
    folder_editing_title: bool,
    folder_title_draft: String,
    drawer: Option<DrawerMode>,
    context_menu: Option<ContextMenuState>,
    context_target: Option<ItemLocation>,

    pending_press: Option<PendingPress>,
    dragging: Option<DragState>,
    dim_dragging: bool,
    mouse_norm: (f32, f32),
    last_frame: Instant,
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
            folder_editing_title: false,
            folder_title_draft: String::new(),
            drawer: None,
            context_menu: None,
            context_target: None,
            pending_press: None,
            dragging: None,
            dim_dragging: false,
            mouse_norm: (0.5, 0.5),
            last_frame: Instant::now(),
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
        let drag_preview = self.dragging.as_ref().and_then(|d| d.preview_slot);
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
            self.folder_editing_title,
            &self.folder_title_draft,
            self.drawer.as_ref(),
            &self.catalog,
            self.context_menu.as_ref(),
            dragging_id.as_deref(),
            drag_preview,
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
        self.last_frame = Instant::now();
        self.update_frame_timer();
    }

    fn hide(&mut self) {
        if !self.visible || self.closing {
            return;
        }
        self.cancel_drag();
        self.context_menu = None;
        self.folder_editing_title = false;
        self.closing = true;
        kill_timer(self.host, TIMER_FRAME);
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);
        let d = self.scene.animate_close(self.motion());
        set_timer(self.host, TIMER_HIDE, d.as_millis().max(120) as u32);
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

    fn update_frame_timer(&self) {
        if self.visible
            && !self.closing
            && (self.scene.bg.is_animated() || self.scene.has_pending_fx())
        {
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
            WinEvent::DisplayChanged => {
                let m = monitor_under_cursor();
                self.monitor = m;
                move_overlay(self.overlay, &m);
                self.scene.resize(m, &self.board, effective_dark(&self.board.settings));
                self.dirty = true;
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
                self.drawer = Some(DrawerMode::Settings);
                if !self.visible {
                    self.show();
                } else {
                    self.dirty = true;
                }
            }
            CMD_BG_LIVE => self.set_background(BackgroundKind::LiveDesktopBlur),
            CMD_BG_AURORA => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk)),
            CMD_BG_NEBULA => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::LiquidNebula)),
            CMD_BG_CYBER => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CyberGrid3D)),
            CMD_BG_CRYSTAL => self.set_background(BackgroundKind::BuiltinShader(BuiltinPreset::CrystalWarp3D)),
            CMD_BG_STUDIO => {
                self.drawer = Some(DrawerMode::BackgroundStudio);
                if !self.visible {
                    self.show();
                } else {
                    self.dirty = true;
                }
            }
            CMD_QUIT => self.should_quit = true,
            _ => {}
        }
    }

    fn set_background(&mut self, kind: BackgroundKind) {
        self.board.background.active = kind;
        self.save();
        let dark = effective_dark(&self.board.settings);
        self.scene.apply_background(&self.board.background, dark);
        self.update_frame_timer();
        self.dirty = true;
    }

    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scene.scale, y as f32 / self.scene.scale)
    }

    fn on_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        let (dw, dh) = self.monitor.dip_size();
        self.mouse_norm = ((dx / dw).clamp(0.0, 1.0), (dy / dh).clamp(0.0, 1.0));

        if self.dim_dragging {
            if let Some(sr) = self.scene.dim_slider_rect {
                let frac = ((dx - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0);
                self.board.background.dim_opacity = frac * 0.78;
                self.scene.bg.set_dim(self.board.background.dim_opacity);
                self.dirty = true;
            }
            return;
        }

        // Upgrade pending press to drag if cursor moves > 6 DIPs
        if self.dragging.is_none() {
            if let Some(ref p) = self.pending_press {
                if !p.on_delete_badge {
                    if let Some(loc) = p.loc {
                        if (dx - p.start_dip.0).hypot(dy - p.start_dip.1) > 6.0 {
                            self.begin_drag(loc, (dx, dy));
                        }
                    }
                }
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
                self.open_folder,
                self.current_page,
                (dx, dy),
            );
            match intent {
                DragIntent::EdgePageFlip { dir } => {
                    if d.preview_slot.take().is_some() {
                        self.dirty = true;
                    }
                    if d.edge_dir != dir {
                        d.edge_dir = dir;
                        set_timer(self.host, TIMER_EDGE_FLIP, 520);
                    }
                    self.scene.set_merge_target(None, m);
                }
                DragIntent::MergeIntoSlot { page, slot } | DragIntent::InsertIntoFolder { page, slot } => {
                    if d.preview_slot.take().is_some() {
                        self.dirty = true;
                    }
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
                DragIntent::ReorderInPage { page, index } => {
                    d.edge_dir = 0;
                    kill_timer(self.host, TIMER_EDGE_FLIP);
                    self.scene.set_merge_target(None, m);
                    if d.preview_slot != Some((page, index)) {
                        d.preview_slot = Some((page, index));
                        self.dirty = true;
                    }
                }
                _ => {
                    if d.preview_slot.take().is_some() {
                        self.dirty = true;
                    }
                    d.edge_dir = 0;
                    kill_timer(self.host, TIMER_EDGE_FLIP);
                    self.scene.set_merge_target(None, m);
                }
            }
            return;
        }

        // Update hover scale feedback
        let m = self.motion();
        let hover_id = self.hit_item_at((dx, dy)).and_then(|(loc, _, _)| self.item_id_at(loc));
        self.scene.set_hover(hover_id, m);
    }

    fn on_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        let motion = self.motion();

        // Dismiss open context menu on any press outside it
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
            if let Some((loc, _, _)) = self.hit_item_at((dx, dy)) {
                self.open_item_context_menu(loc, (dx, dy));
            } else {
                self.context_target = None;
                self.context_menu = Some(ContextMenuState {
                    origin_dip: (dx, dy),
                    items: vec![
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

        // Check immediate UI HitZones (reverse order so topmost overlays win)
        if let Some(action) = self.hit_ui_action((dx, dy)) {
            self.scene.spawn_bloom(rect(dx - 32.0, dy - 32.0, 64.0, 64.0), 32.0, (dx, dy), motion);
            self.execute_action(action);
            return;
        }

        // Clicking inside drawer background swallows the click
        if self.drawer.is_some() && self.scene.layout.drawer_rect.contains(dx, dy) {
            return;
        }

        // Clicking outside open folder modal closes it
        if let Some((fp, fs)) = self.open_folder {
            let count = get_folder(&self.board, fp, fs).map_or(0, |f| f.items.len());
            let modal = self.scene.layout.folder_modal_rect(count);
            if !modal.contains(dx, dy) {
                if self.folder_editing_title {
                    rename_folder(&mut self.board, fp, fs, &self.folder_title_draft);
                    self.folder_editing_title = false;
                    self.save();
                }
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
                        loc: None,
                        item_id: None,
                        start_dip: (dx, dy),
                        on_delete_badge: false,
                        search_idx: Some(i),
                    });
                    return;
                }
            }
            return;
        }

        // Board/dock/folder item hit
        if let Some((loc, on_delete, _icon_rect)) = self.hit_item_at((dx, dy)) {
            let id = self.item_id_at(loc);
            if let Some(ref k) = id {
                self.scene.set_pressed(k, true, motion);
            }
            self.pending_press = Some(PendingPress {
                loc: Some(loc),
                item_id: id,
                start_dip: (dx, dy),
                on_delete_badge: on_delete,
                search_idx: None,
            });
            if !self.edit_mode && !on_delete {
                set_timer(self.host, TIMER_LONG_PRESS, 450);
            }
        } else if self.drawer.is_some() {
            self.drawer = None;
            self.dirty = true;
        } else if self.edit_mode {
            self.edit_mode = false;
            self.dirty = true;
        } else {
            self.hide();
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
        if let Some(ref k) = p.item_id {
            self.scene.set_pressed(k, false, motion);
        }

        if let Some(si) = p.search_idx {
            if let Some(res) = self.search_results.get(si).cloned() {
                self.launch_and_maybe_hide(&res.item);
            }
            return;
        }

        let Some(loc) = p.loc else { return };

        if self.edit_mode && p.on_delete_badge {
            if let Some(ref k) = p.item_id {
                self.scene.trigger_dip(k, motion);
            }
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

        // Normal click: open folder or launch app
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
                if let Some(app) = get_app(&self.board, ItemLocation::FolderItem { page, folder, item }).cloned() {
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
            preview_slot: None,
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
        if let Some(DrawerMode::AddApp { ref mut scroll, .. }) = self.drawer {
            let step: i32 = if delta > 0 { -2 } else { 2 };
            let next = (*scroll as i32 + step).max(0) as usize;
            *scroll = next.min(self.catalog.len().saturating_sub(1));
            self.dirty = true;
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

    fn on_key(&mut self, vk: u16) {
        match vk {
            // VK_ESCAPE
            0x1B => {
                if self.context_menu.is_some() {
                    self.context_menu = None;
                } else if self.folder_editing_title {
                    self.folder_editing_title = false;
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
                if self.folder_editing_title {
                    if let Some((fp, fs)) = self.open_folder {
                        rename_folder(&mut self.board, fp, fs, &self.folder_title_draft);
                        self.save();
                    }
                    self.folder_editing_title = false;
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
                if self.folder_editing_title {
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
        if self.folder_editing_title {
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
        // If Background Studio is open and a dropped file matches a background format, import it!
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
                let dt = now.saturating_duration_since(self.last_frame).as_secs_f32();
                self.last_frame = now;
                self.scene.bg.tick(dt, self.mouse_norm, self.current_page as f32);
                self.scene.gc_fx(now);
                self.update_frame_timer();
            }
            TIMER_HIDE => self.finish_hide(),
            TIMER_LONG_PRESS => {
                kill_timer(self.host, TIMER_LONG_PRESS);
                if let Some(ref p) = self.pending_press {
                    if let Some(loc) = p.loc {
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
                self.dirty = true;
            }
            HitAction::OpenAddDrawer => {
                self.drawer = match self.drawer {
                    Some(DrawerMode::AddApp { .. }) => None,
                    _ => Some(DrawerMode::AddApp { filter: String::new(), scroll: 0 }),
                };
                self.dirty = true;
            }
            HitAction::OpenBgDrawer => {
                self.drawer = match self.drawer {
                    Some(DrawerMode::BackgroundStudio) => None,
                    _ => Some(DrawerMode::BackgroundStudio),
                };
                self.dirty = true;
            }
            HitAction::OpenSettingsDrawer => {
                self.drawer = match self.drawer {
                    Some(DrawerMode::Settings) => None,
                    _ => Some(DrawerMode::Settings),
                };
                self.dirty = true;
            }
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
                self.scene.apply_background(&self.board.background, dark);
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
                self.scene.refresh_palette(effective_dark(&self.board.settings));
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
            ContextCmd::EditItem => {
                if let Some(loc) = target {
                    if let Some(app) = get_app(&self.board, loc).cloned() {
                        self.drawer = Some(DrawerMode::EditItem {
                            loc,
                            name: app.name,
                            target_summary: app.target.display_summary(),
                            icon_path: app.icon_path,
                        });
                    } else if let ItemLocation::PageSlot { page, slot } = loc {
                        if let Some(f) = get_folder(&self.board, page, slot) {
                            self.drawer = Some(DrawerMode::EditItem {
                                loc,
                                name: f.name.clone(),
                                target_summary: format!("Folder ({} items)", f.items.len()),
                                icon_path: None,
                            });
                        }
                    }
                }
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
            ContextCmd::OpenBgStudio => self.drawer = Some(DrawerMode::BackgroundStudio),
            ContextCmd::OpenSettings => self.drawer = Some(DrawerMode::Settings),
            ContextCmd::RescanApps => {
                self.catalog = discover_installed_apps();
                self.update_search();
            }
        }
        self.dirty = true;
    }

    fn open_item_context_menu(&mut self, loc: ItemLocation, at_dip: (f32, f32)) {
        self.context_target = Some(loc);
        let is_folder = matches!(loc, ItemLocation::PageSlot { page, slot } if get_folder(&self.board, page, slot).is_some());
        let in_dock = matches!(loc, ItemLocation::Dock { .. });
        let mut items = Vec::new();
        if !is_folder {
            items.push(("Open".into(), ContextCmd::Open, false));
            items.push(("Run as Administrator".into(), ContextCmd::OpenAdmin, false));
        }
        items.push(("Edit Entry...".into(), ContextCmd::EditItem, false));
        if !is_folder && !in_dock {
            items.push(("Pin to Dock".into(), ContextCmd::MoveToDock, false));
        }
        items.push((
            if self.edit_mode { "Exit Edit Mode".into() } else { "Edit Layout".into() },
            ContextCmd::ToggleEditMode,
            false,
        ));
        items.push(("Remove".into(), ContextCmd::RemoveItem, true));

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

    fn hit_item_at(&self, pt: (f32, f32)) -> Option<(ItemLocation, bool, deck_core::Rect)> {
        let l = &self.scene.layout;

        // Open folder modal takes priority
        if let Some((fp, fs)) = self.open_folder {
            if let Some(f) = get_folder(&self.board, fp, fs) {
                let modal = l.folder_modal_rect(f.items.len());
                for i in 0..f.items.len() {
                    let r = l.folder_item_rect(modal, i, f.items.len());
                    if r.contains(pt.0, pt.1) {
                        let icon_r = rect(r.cx() - l.icon_size * 0.5, r.y + 8.0, l.icon_size, l.icon_size);
                        let del_hit = (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 13.0;
                        return Some((
                            ItemLocation::FolderItem { page: fp, folder: fs, item: i },
                            del_hit,
                            icon_r,
                        ));
                    }
                }
            }
            return None;
        }

        // Dock items
        for i in 0..self.board.dock.len() {
            let r = l.dock_slot_rect(i);
            if r.inset(-4.0, -4.0).contains(pt.0, pt.1) {
                let del_hit = (pt.0 - (r.x + 8.0)).hypot(pt.1 - (r.y + 8.0)) <= 13.0;
                return Some((ItemLocation::Dock { index: i }, del_hit, r));
            }
        }

        // Current page grid slots
        if let Some(page) = self.board.pages.get(self.current_page) {
            for i in 0..page.slots.len() {
                let r = l.tile_rect(i);
                if r.contains(pt.0, pt.1) {
                    let icon_r = l.slot_icon_rect(i);
                    let del_hit = (pt.0 - (icon_r.x + 8.0)).hypot(pt.1 - (icon_r.y + 8.0)) <= 13.0;
                    return Some((
                        ItemLocation::PageSlot { page: self.current_page, slot: i },
                        del_hit,
                        icon_r,
                    ));
                }
            }
        }
        None
    }

    fn item_id_at(&self, loc: ItemLocation) -> Option<String> {
        match loc {
            ItemLocation::PageSlot { page, slot } => {
                self.board.pages.get(page)?.slots.get(slot).map(|s| s.id().to_string())
            }
            ItemLocation::FolderItem { page, folder, item } => {
                get_app(&self.board, ItemLocation::FolderItem { page, folder, item }).map(|a| a.id.clone())
            }
            ItemLocation::Dock { index } => self.board.dock.get(index).map(|a| a.id.clone()),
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

    fn is_typing(&self) -> bool {
        self.folder_editing_title
            || matches!(self.drawer, Some(DrawerMode::EditItem { .. }))
            || !self.search_query.is_empty()
    }
}

fn effective_dark(settings: &Settings) -> bool {
    match settings.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => system_dark_theme(),
    }
}
