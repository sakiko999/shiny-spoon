//! Taskbar pointer gestures, activation and context menus.

use super::{
    read_local_clock, App, PendingTaskbarPress, TaskbarPinDrag, TOOLTIP_DWELL_MS, VK_CONTROL_CODE,
};
use crate::apps::launch_target;
use crate::scene::DrawerMode;
use crate::shell_native;
use crate::taskbar_ui::TaskbarUi;
use crate::win_tracker;
use crate::window::{
    kill_timer, set_timer, sync_desktop_zorder, DesktopMode, MouseBtn, TIMER_TASKBAR_TOOLTIP,
};
use deck_core::edit::{pin_app_to_dock, reorder_dock_pin};
use deck_core::model::{make_id, AppItem};
use deck_core::taskbar::{
    build_chrome_context_menu, build_item_context_menu, hit_test_taskbar, resolve_pin,
    SystemButton, TaskbarEntry, TaskbarHit, TaskbarLayout, TaskbarMenuCmd,
};
use std::time::Instant;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

/// Accept only visible pins under the release point. Re-check the source
/// identity in case the row was rebuilt while the pointer was captured.
fn pin_target(
    layout: &TaskbarLayout,
    entries: &[TaskbarEntry],
    point: (f32, f32),
    source: usize,
    key: &str,
) -> Option<usize> {
    let moved = entries.iter().find(|e| e.pin_index == Some(source))?;
    if moved.key != key {
        return None;
    }
    let TaskbarHit::AppSlot { index, .. } = hit_test_taskbar(layout, entries, point)? else {
        return None;
    };
    entries.get(index)?.pin_index
}

impl App {
    fn taskbar_dip(&self, x: i32, y: i32) -> (f32, f32) {
        let k = self
            .taskbar_ui
            .as_ref()
            .map_or(self.scene.scale, TaskbarUi::scale);
        (x as f32 / k, y as f32 / k)
    }

    pub(super) fn on_taskbar_move(&mut self, x: i32, y: i32) {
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
                ui.update_pin_drag((dx, dy), vx, motion);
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

    pub(super) fn on_taskbar_leave(&mut self) {
        kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
        self.pending_tb_tooltip = None;
        self.taskbar_hovered = None;
        let motion = self.motion();
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.on_pointer_leave(motion);
        }
        self.update_frame_timer();
    }

    pub(super) fn on_taskbar_capture_lost(&mut self) {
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

    pub(super) fn on_taskbar_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
        if self.pending_tb_press.is_some() || self.tb_pin_drag.is_some() {
            self.on_taskbar_capture_lost();
            return;
        }
        let (dx, dy) = self.taskbar_dip(x, y);
        self.last_tb_cursor_dip = (dx, dy);
        let motion = self.motion();

        kill_timer(self.host, TIMER_TASKBAR_TOOLTIP);
        self.pending_tb_tooltip = None;
        if let Some(ref mut ui) = self.taskbar_ui {
            ui.hide_tooltip(motion);
        }

        // The footer swallows clicks, including the counter and disabled arrows.
        if let Some(delta) = self
            .taskbar_ui
            .as_ref()
            .and_then(|ui| ui.popover_step_at((dx, dy)))
        {
            if btn == MouseBtn::Left {
                self.step_taskbar_list(delta);
            }
            return;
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
                if btn == MouseBtn::Left {
                    self.execute_taskbar_menu_cmd(c);
                }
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

    pub(super) fn on_taskbar_release(&mut self, btn: MouseBtn, x: i32, y: i32) {
        let point = self.taskbar_dip(x, y);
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
            let destination = self.pending_tb_press.take().and_then(|press| {
                let key = press.entry_key?;
                if resolve_pin(&self.board.dock, &self.taskbar_entries, &key)? != drag.from_pin_idx
                {
                    return None;
                }
                pin_target(
                    self.taskbar_ui.as_ref()?.layout(),
                    &self.taskbar_entries,
                    point,
                    drag.from_pin_idx,
                    &key,
                )
            });
            self.taskbar_dirty = true;
            if destination
                .is_some_and(|index| reorder_dock_pin(&mut self.board, drag.from_pin_idx, index))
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

        let released = self
            .taskbar_ui
            .as_ref()
            .and_then(|ui| hit_test_taskbar(ui.layout(), &self.taskbar_entries, point));
        if released.as_ref() != Some(&press.hit) {
            self.update_frame_timer();
            return;
        }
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

    fn step_taskbar_list(&mut self, delta: isize) -> bool {
        let motion = self.motion();
        let Some(ui) = self.taskbar_ui.as_mut() else {
            return false;
        };
        let Some(regions) = ui.step_popover(delta, &self.taskbar_entries, &mut self.icons, motion)
        else {
            return false;
        };
        self.apply_taskbar_regions(&regions);
        self.update_frame_timer();
        true
    }

    pub(super) fn on_taskbar_wheel(&mut self, delta: i32) {
        if self.step_taskbar_list(-(delta.signum() as isize)) {
            return;
        }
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
                if let Some(index) = resolve_pin(&self.board.dock, &self.taskbar_entries, &key) {
                    self.board.dock.remove(index);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::{
        taskbar::{compute_taskbar_layout, merge_taskbar_entries, ClockMetrics, RunningWindow},
        AppTarget,
    };

    #[test]
    fn pin_release_uses_current_visible_neighbors_and_rejects_stale_sources() {
        let pins: Vec<_> = (0..3)
            .map(|id| AppItem {
                id: id.to_string(),
                name: id.to_string(),
                target: AppTarget::ShellApp {
                    aumid: id.to_string(),
                },
                icon_path: None,
                accent_hex: None,
            })
            .collect();
        let running = RunningWindow {
            hwnd: 1,
            title: "note".into(),
            exe_path: "notepad.exe".into(),
            aumid: None,
            is_active: true,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        };
        let entries = merge_taskbar_entries(&pins, &[running], &[]);
        let layout = compute_taskbar_layout(
            1920.,
            1080.,
            1.,
            &entries,
            ClockMetrics::estimated(1., 10, 8),
        );
        let target = |x, y, source| pin_target(&layout, &entries, (x, y), 0, source);
        let destination = layout.app_slots[2];
        assert_eq!(target(destination.cx(), destination.cy(), "0"), Some(2));
        assert_eq!(
            target(destination.right() - 1., destination.cy(), "0"),
            Some(2)
        );
        assert_eq!(target(destination.cx(), 0., "0"), None);
        assert_eq!(target(layout.home_btn.cx(), destination.cy(), "0"), None);
        assert_eq!(
            target(layout.app_slots[3].cx(), destination.cy(), "0"),
            None
        );
        assert_eq!(target(destination.cx(), destination.cy(), "stale"), None);
    }
}
