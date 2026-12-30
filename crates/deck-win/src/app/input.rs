//! Event dispatch, keyboard editing and file drops.

use super::{read_local_clock, App, PressKind};
use crate::scene::{DrawerMode, HitAction};
use crate::shell_native;
use crate::win_util::startup_enabled;
use crate::window::{
    kill_timer, set_timer, sync_desktop_zorder, DesktopMode, WinEvent, TIMER_EDGE_FLIP,
    TIMER_FRAME, TIMER_LONG_PRESS, TIMER_REHIDE_FOLLOWUP, TIMER_SHELL_CHECK, TIMER_TASKBAR_CLOCK,
    TIMER_TASKBAR_TOOLTIP, TIMER_ZORDER_GUARD,
};
use deck_core::edit::rename_folder;
use deck_core::layout::SearchMove;
use deck_core::model::CustomBgType;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn first_background(paths: &[PathBuf]) -> Option<(&Path, CustomBgType)> {
    paths.iter().find_map(|path| {
        let kind = CustomBgType::from_extension(path.extension()?.to_str()?)?;
        Some((path.as_path(), kind))
    })
}

fn history_shortcut(vk: u16, ctrl: bool, alt: bool, shift: bool) -> Option<bool> {
    if !ctrl || alt {
        return None;
    }
    match vk {
        0x5a => Some(shift),
        0x59 if !shift => Some(true),
        _ => None,
    }
}

fn list_key(vk: u16) -> Option<SearchMove> {
    Some(match vk {
        0x21 => SearchMove::Page(-1),
        0x22 => SearchMove::Page(1),
        0x23 => SearchMove::Last,
        0x24 => SearchMove::First,
        0x25 => SearchMove::Left,
        0x26 => SearchMove::Up,
        0x27 => SearchMove::Right,
        0x28 => SearchMove::Down,
        _ => return None,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum DrawerKey {
    Close,
    Save,
    Erase,
    Page(isize),
    Ignore,
}

fn drawer_key(mode: &DrawerMode, vk: u16) -> DrawerKey {
    match (mode, vk) {
        (_, 0x1b) => DrawerKey::Close,
        (DrawerMode::EditItem { .. }, 0x0d) => DrawerKey::Save,
        (DrawerMode::EditItem { .. }, 0x08) => DrawerKey::Erase,
        (DrawerMode::AddApp { .. }, 0x21 | 0x25) => DrawerKey::Page(-1),
        (DrawerMode::AddApp { .. }, 0x22 | 0x27) => DrawerKey::Page(1),
        (DrawerMode::AddApp { .. }, 0x24) => DrawerKey::Page(isize::MIN),
        (DrawerMode::AddApp { .. }, 0x23) => DrawerKey::Page(isize::MAX),
        _ => DrawerKey::Ignore,
    }
}

impl App {
    fn taskbar_list_open(&self) -> bool {
        self.taskbar_ui
            .as_ref()
            .is_some_and(|u| u.menu_open() || u.overflow_open())
    }

    fn poll_icons(&mut self) {
        if self.icons.poll() {
            self.dirty = true;
            self.taskbar_dirty = true;
        }
    }

    pub(super) fn handle_event(&mut self, ev: WinEvent) {
        if self.route_cards(&ev) || self.route_overview(&ev) {
            return;
        }
        if matches!(
            &ev,
            WinEvent::Press(..)
                | WinEvent::Wheel(..)
                | WinEvent::TaskbarPress(..)
                | WinEvent::SessionLocked(true)
                | WinEvent::TaskbarWheel(..)
        ) {
            self.clear_navigation();
        }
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
            WinEvent::IconsReady => self.poll_icons(),
            WinEvent::TrackerWake => self.handle_tracker_events(),
            WinEvent::ShellHook(code, target_hwnd) => self.handle_shell_hook(code, target_hwnd),
            WinEvent::ExplorerRestarted => self.handle_explorer_restarted(),
            WinEvent::AppBarPosChanged => self.check_work_area_strip(),
            WinEvent::AppBarFullscreen(active) => {
                self.appbar_fullscreen = active;
                self.refresh_fullscreen_and_power();
            }
            WinEvent::SettingChanged => self.handle_settings_change(),
            WinEvent::PowerChanged => {
                self.background_policy.refresh_power();
                self.refresh_fullscreen_and_power();
            }
            WinEvent::ConnectionChanged(connection) => {
                self.background_policy.connection = connection;
                self.refresh_fullscreen_and_power();
            }
            WinEvent::SessionLocked(locked) => {
                self.session_locked = locked;
                if locked {
                    self.dismiss_context();
                    self.cancel_drag();
                    self.on_taskbar_capture_lost();
                } else {
                    self.background_policy.refresh_power();
                    self.reconcile_monitor(true);
                    self.refresh_shell_surfaces();
                    self.check_work_area_strip();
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
            WinEvent::DropFiles(Some(paths)) => self.on_drop_files(paths),
            WinEvent::DropFiles(None) => {
                self.cancel_drag();
                crate::report_error("The drop includes an invalid path or is too large. Try fewer files (up to 512).");
            }
            WinEvent::TaskbarMove(x, y) => self.on_taskbar_move(x, y),
            WinEvent::TaskbarLeave => self.on_taskbar_leave(),
            WinEvent::TaskbarPress(btn, x, y) => self.on_taskbar_press(btn, x, y),
            WinEvent::TaskbarRelease(btn, x, y) => self.on_taskbar_release(btn, x, y),
            WinEvent::TaskbarWheel(delta) => self.on_taskbar_wheel(delta),
            WinEvent::TaskbarDismissPopovers => self.close_taskbar_popovers(),
            WinEvent::TaskbarCaptureLost => self.on_taskbar_capture_lost(),
            WinEvent::DesktopCaptureLost => self.cancel_drag(),
            WinEvent::Deactivated => {
                self.clear_navigation();
                self.cancel_drag();
            }
            WinEvent::Timer(id) => self.on_timer(id),
            WinEvent::DpiChanged | WinEvent::DisplayChanged => self.reconcile_monitor(true),
        }
    }

    pub(super) fn commit_active_title_edit(&mut self) {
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
        if vk == 0x1B && (self.tb_pin_drag.is_some() || self.pending_tb_press.is_some()) {
            self.on_taskbar_capture_lost();
            return;
        }
        if vk == 0x1B
            && (self.dragging.is_some()
                || self.pending_press.is_some()
                || self.dim_drag_origin.is_some())
        {
            self.cancel_drag();
            return;
        }
        if self.dragging.is_some() || self.dim_drag_origin.is_some() {
            return;
        }
        if matches!(vk, 0x59 | 0x5a) {
            use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
            let down = |key| unsafe { GetKeyState(key) < 0 };
            if let Some(redo) = history_shortcut(vk, down(0x11), down(0x12), down(0x10)) {
                if !self.is_typing()
                    && !self.search_focused
                    && !self.taskbar_list_open()
                    && self.pending_press.is_none()
                    && self.pending_tb_press.is_none()
                    && self.tb_pin_drag.is_none()
                    && self.context_menu.is_none()
                    && self.drawer.is_none()
                    && !self.session_locked
                {
                    self.travel_history(redo);
                }
                return;
            }
        }
        if self.pending_press.is_some() {
            self.cancel_drag();
        }
        if self.taskbar_list_open() {
            if vk == 0x1B {
                self.close_taskbar_popovers();
            }
            return;
        }
        if let Some(menu) = &mut self.context_menu {
            match vk {
                0x1B => self.dismiss_context(),
                0x0D => {
                    if let Some(cmd) = menu.command() {
                        self.execute_context_cmd(cmd);
                    }
                }
                _ => {
                    if let Some(step) = list_key(vk) {
                        menu.navigate(&self.scene.layout, step);
                        self.dirty = true;
                    }
                }
            }
            return;
        }
        if let Some(mode) = &mut self.drawer {
            match drawer_key(mode, vk) {
                DrawerKey::Close => self.execute_action(HitAction::CloseDrawer),
                DrawerKey::Save => self.execute_action(HitAction::SaveItemEdit),
                DrawerKey::Erase => {
                    if let DrawerMode::EditItem { name, .. } = mode {
                        self.dirty |= name.pop().is_some();
                    }
                }
                DrawerKey::Page(delta) => self.step_catalog(delta),
                DrawerKey::Ignore => {}
            }
            return;
        }
        if !self.is_typing() && self.navigation_key(vk) {
            return;
        }
        if self.open_folder.is_some() && matches!(vk, 0x21 | 0x22 | 0x25 | 0x27) {
            self.step_folder(if matches!(vk, 0x21 | 0x25) { -1 } else { 1 });
            return;
        }
        if self.search_active() {
            if let Some(step) = list_key(vk) {
                self.move_search(step);
                return;
            }
        }
        match vk {
            // VK_ESCAPE
            0x1B => {
                if self.folder_editing_title || self.editing_folder_card.is_some() {
                    self.folder_editing_title = false;
                    self.editing_folder_card = None;
                } else if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_focused = false;
                    self.update_search();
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
                } else if self.search_active() {
                    self.cancel_search_press();
                    if let Some(res) = self
                        .search_selected
                        .and_then(|index| self.search_results.get(index))
                        .cloned()
                    {
                        self.launch_and_maybe_demote(&res.item);
                    }
                }
            }
            // VK_BACK
            0x08 => {
                if self.folder_editing_title || self.editing_folder_card.is_some() {
                    self.folder_title_draft.pop();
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
        if ch.is_control()
            || self.taskbar_list_open()
            || self.context_menu.is_some()
            || self.dragging.is_some()
            || self.dim_drag_origin.is_some()
        {
            return;
        }
        if self.pending_press.is_some() {
            self.cancel_drag();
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
        if self.folder_editing_title || self.editing_folder_card.is_some() {
            if self.folder_title_draft.chars().count() < 28 {
                self.folder_title_draft.push(ch);
                self.dirty = true;
            }
            return;
        }
        self.clear_navigation();
        self.open_folder = None;
        self.search_focused = true;
        self.search_query.push(ch);
        self.update_search();
        self.dirty = true;
    }

    fn on_drop_files(&mut self, paths: Vec<PathBuf>) {
        self.dismiss_context();
        self.cancel_drag();
        if matches!(
            self.drawer,
            Some(DrawerMode::Settings | DrawerMode::EditItem { .. })
        ) {
            return;
        }
        if matches!(self.drawer, Some(DrawerMode::BackgroundStudio)) {
            if let Some((path, kind)) = first_background(&paths) {
                self.import_custom_bg(path, kind);
            } else {
                crate::report_error("Choose a supported image, video, OBJ model or HLSL shader for Background Studio.");
            }
            return;
        }
        self.import_shortcuts(&paths);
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
                    self.dirty |= d.flip_preview(self.board.pages.len());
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
                // A full Windows message queue can reject a worker wake-up.
                self.poll_icons();
                self.background_policy.refresh_power();
                if !self.session_locked {
                    // Display notifications can precede a usable primary monitor.
                    self.reconcile_monitor(false);
                    if self
                        .scene
                        .bg
                        .recover_failed_video(self.board.settings.bg_quality)
                    {
                        self.scene.refresh_palette(self.appearance);
                        self.dirty = true;
                    }
                    self.tray.retry_if_missing();
                    if self.shell_followups_left > 0 && !self.trial {
                        self.shell_followups_left -= 1;
                        shell_native::rehide_after_explorer_restart(
                            self.taskbar_ui.is_some(),
                            true,
                        );
                    }
                }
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

    fn is_typing(&self) -> bool {
        self.folder_editing_title
            || self.editing_folder_card.is_some()
            || !self.search_query.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_drop_picks_one_supported_source_and_never_falls_back_to_app_import() {
        let paths: Vec<_> = ["notes.txt", "tool.exe", "海面.OBJ", "other.png"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(
            first_background(&paths),
            Some((paths[2].as_path(), CustomBgType::Model3D))
        );
        assert_eq!(first_background(&paths[..2]), None);
        assert_eq!(first_background(&[]), None);
    }

    #[test]
    fn virtual_keys_map_to_search_movement_only() {
        use SearchMove::*;
        for (vk, step) in [
            (0x21, Page(-1)),
            (0x22, Page(1)),
            (0x23, Last),
            (0x24, First),
            (0x25, Left),
            (0x26, Up),
            (0x27, Right),
            (0x28, Down),
        ] {
            assert_eq!(list_key(vk), Some(step));
        }
        for vk in [0x08, 0x0d, 0x1b, 0x20, 0x41, 0x71] {
            assert_eq!(list_key(vk), None);
        }
    }

    #[test]
    fn drawers_own_navigation_escape_and_editing_keys() {
        let mut board = deck_core::Board::default();
        let (page, slot) = deck_core::edit::create_empty_folder(
            &mut board,
            0,
            "名称",
            deck_core::FolderSize::Medium,
        );
        let edit =
            DrawerMode::edit(&board, deck_core::ItemLocation::PageSlot { page, slot }).unwrap();
        assert!(
            matches!(&edit,DrawerMode::EditItem {can_change_icon:false,name,..} if name=="名称")
        );
        let catalog = DrawerMode::AddApp { page: 1 };
        for mode in [
            &DrawerMode::Settings,
            &DrawerMode::BackgroundStudio,
            &catalog,
            &edit,
        ] {
            assert_eq!(drawer_key(mode, 0x1b), DrawerKey::Close);
            assert_eq!(drawer_key(mode, 0x71), DrawerKey::Ignore);
            if mode != &edit {
                assert_eq!(drawer_key(mode, 0x08), DrawerKey::Ignore);
                assert_eq!(drawer_key(mode, 0x0d), DrawerKey::Ignore);
            }
            for (key, delta) in [
                (0x21, -1),
                (0x22, 1),
                (0x23, isize::MAX),
                (0x24, isize::MIN),
                (0x25, -1),
                (0x27, 1),
            ] {
                let expected = if mode == &catalog {
                    DrawerKey::Page(delta)
                } else {
                    DrawerKey::Ignore
                };
                assert_eq!(drawer_key(mode, key), expected);
            }
        }
        assert_eq!(drawer_key(&edit, 0x08), DrawerKey::Erase);
        assert_eq!(drawer_key(&edit, 0x0d), DrawerKey::Save);
    }
}

#[cfg(test)]
mod history_shortcut_tests {
    use super::*;
    #[test]
    fn ctrl_z_and_ctrl_y_leave_altgr_and_unmodified_text_alone() {
        for key in [0x59, 0x5a] {
            assert_eq!(history_shortcut(key, false, false, false), None);
            assert_eq!(history_shortcut(key, true, true, false), None);
        }
        assert_eq!(history_shortcut(0x5a, true, false, false), Some(false));
        assert_eq!(history_shortcut(0x5a, true, false, true), Some(true));
        assert_eq!(history_shortcut(0x59, true, false, false), Some(true));
        assert_eq!(history_shortcut(0x59, true, false, true), None);
        assert_eq!(history_shortcut(0x58, true, false, false), None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverviewAction {
    Preview(usize),
    Select(usize),
    Cancel,
    Ignore,
}

fn overview_action(
    grid: &crate::scene::OverviewLayout,
    selected: usize,
    event: &WinEvent,
) -> OverviewAction {
    use OverviewAction::*;
    let end = grid.count.saturating_sub(1);
    let advance = |by: isize| Preview(selected.saturating_add_signed(by).min(end));
    match event {
        WinEvent::KeyDown(0x1b | 0x72 | 0x08) => Cancel,
        WinEvent::KeyDown(0x0d) => Select(selected),
        WinEvent::KeyDown(0x25) => advance(-1),
        WinEvent::KeyDown(0x27 | 0x09) => advance(1),
        WinEvent::KeyDown(0x26) => advance(-(grid.cols as isize)),
        WinEvent::KeyDown(0x28) => advance(grid.cols as isize),
        WinEvent::KeyDown(0x21) => advance(-(grid.capacity as isize)),
        WinEvent::KeyDown(0x22) => advance(grid.capacity as isize),
        WinEvent::KeyDown(0x24) => Preview(0),
        WinEvent::KeyDown(0x23) => Preview(end),
        WinEvent::Wheel(delta, _) if *delta != 0 => advance(-(delta.signum() as isize)),
        // Accept digits on WM_CHAR, never on keydown. Otherwise the following
        // WM_CHAR would type the chosen page number into desktop search.
        WinEvent::Char(c @ '1'..='9') => {
            let index = (*c as u8 - b'1') as usize;
            if index < grid.count {
                Select(index)
            } else {
                Ignore
            }
        }
        _ => Ignore,
    }
}

pub(super) fn dismiss_panel(event: &WinEvent) -> bool {
    matches!(
        event,
        WinEvent::TaskbarPress(..)
            | WinEvent::TaskbarWheel(_)
            | WinEvent::DesktopCaptureLost
            | WinEvent::Hotkey
            | WinEvent::ToggleRequest
            | WinEvent::TrayLeftClick
            | WinEvent::TrayRightClick
            | WinEvent::MenuCommand(_)
            | WinEvent::SessionLocked(true)
            | WinEvent::SettingChanged
            | WinEvent::DpiChanged
            | WinEvent::DisplayChanged
            | WinEvent::Deactivated
            | WinEvent::DropFiles(_)
            | WinEvent::AppBarFullscreen(true)
    )
}

impl App {
    pub(super) fn can_show_panel(&self) -> bool {
        !(self.session_locked
            || self.board.pages.is_empty()
            || self.is_typing()
            || self.drawer.is_some()
            || self.open_folder.is_some()
            || self.context_menu.is_some()
            || self.dragging.is_some()
            || self.dim_drag_origin.is_some()
            || self.pending_press.is_some()
            || self.taskbar_list_open()
            || self.tb_pin_drag.is_some()
            || self.pending_tb_press.is_some())
    }

    fn finish_overview(&mut self, page: Option<usize>) {
        self.overview = None;
        self.overview_press = None;
        if let Some(page) = page.filter(|p| *p < self.board.pages.len()) {
            if page != self.current_page {
                self.current_page = page;
                self.focus_first_tile();
            }
        }
        self.dirty = true;
    }

    fn route_overview(&mut self, event: &WinEvent) -> bool {
        use crate::scene::{OverviewHit, OverviewLayout};
        use crate::window::MouseBtn;
        let Some(selected) = self.overview else {
            let trigger = matches!(
                event,
                WinEvent::KeyDown(0x72) | WinEvent::Press(MouseBtn::Middle, ..)
            );
            if !trigger || !self.can_show_panel() {
                return false;
            }
            self.overview = Some(self.current_page);
            self.overview_press = None;
            self.scene.set_hover(None, self.motion());
            self.dirty = true;
            return true;
        };
        let grid = OverviewLayout::new(&self.scene.layout, self.board.pages.len(), selected);
        let hit =
            |x: i32, y: i32| grid.hit(x as f32 / self.scene.scale, y as f32 / self.scene.scale);
        let action = match event {
            WinEvent::Press(MouseBtn::Left, x, y) => {
                self.overview_press = hit(*x, *y);
                return true;
            }
            WinEvent::Release(MouseBtn::Left, x, y) => {
                let target = self
                    .overview_press
                    .take()
                    .filter(|t| Some(*t) == hit(*x, *y));
                match target {
                    Some(OverviewHit::Page(page)) => OverviewAction::Select(page),
                    Some(OverviewHit::Previous) => {
                        OverviewAction::Preview(grid.first.saturating_sub(grid.capacity))
                    }
                    Some(OverviewHit::Next) => OverviewAction::Preview(grid.first + grid.capacity),
                    Some(OverviewHit::Close) => OverviewAction::Cancel,
                    None => OverviewAction::Ignore,
                }
            }
            WinEvent::Press(..) => OverviewAction::Cancel,
            WinEvent::Move(..) | WinEvent::Leave | WinEvent::Release(..) => return true,
            WinEvent::KeyDown(_) | WinEvent::Char(_) | WinEvent::Wheel(..) => {
                overview_action(&grid, selected, event)
            }
            event if dismiss_panel(event) => {
                self.finish_overview(None);
                return false;
            }
            _ => return false,
        };
        match action {
            OverviewAction::Cancel => self.finish_overview(None),
            OverviewAction::Select(page) => self.finish_overview(Some(page)),
            OverviewAction::Preview(page) => {
                self.overview_press = None;
                self.overview = Some(page.min(grid.count.saturating_sub(1)));
                self.dirty |= page != selected;
            }
            OverviewAction::Ignore => {}
        }
        true
    }
}

#[cfg(test)]
mod overview_input_tests {
    use super::*;
    use crate::scene::OverviewLayout;
    use deck_core::layout::ScreenLayout;
    use OverviewAction::*;

    #[test]
    fn overview_does_not_commit_on_keydown_or_cancel() {
        let grid = OverviewLayout::new(&ScreenLayout::compute(1366., 768., 6, 4, 64., 0, 3), 3, 0);
        assert_eq!(overview_action(&grid, 0, &WinEvent::KeyDown(0x33)), Ignore);
        assert_eq!(overview_action(&grid, 0, &WinEvent::Char('3')), Select(2));
        assert_eq!(overview_action(&grid, 0, &WinEvent::Char('4')), Ignore);
        assert_eq!(
            overview_action(&grid, 0, &WinEvent::KeyDown(0x27)),
            Preview(1)
        );
        assert_eq!(overview_action(&grid, 1, &WinEvent::KeyDown(0x1b)), Cancel);
        assert_eq!(
            overview_action(&grid, 2, &WinEvent::KeyDown(0x0d)),
            Select(2)
        );
        assert_eq!(
            overview_action(&grid, 2, &WinEvent::Wheel(-120, false)),
            Preview(2)
        );
    }

    #[test]
    fn overview_tail_group_keeps_every_page_reachable() {
        let layout = ScreenLayout::compute(1280., 720., 6, 4, 64., 0, 31);
        let mut selected = 0;
        for _ in 0..32 {
            let grid = OverviewLayout::new(&layout, 31, selected);
            if let Preview(n) = overview_action(&grid, selected, &WinEvent::KeyDown(0x22)) {
                selected = n
            }
        }
        assert_eq!(selected, 30);
        let grid = OverviewLayout::new(&layout, 31, selected);
        assert_eq!(
            overview_action(&grid, selected, &WinEvent::KeyDown(0x24)),
            Preview(0)
        );
    }
}
