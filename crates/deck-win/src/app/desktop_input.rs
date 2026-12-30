//! Desktop hit testing, drag-and-drop and pointer gestures.

use super::{App, DragState, PendingPress, PressKind};
use crate::scene::{ContextCmd, DrawerMode, HitAction};
use crate::window::{kill_timer, set_timer, MouseBtn, TIMER_EDGE_FLIP, TIMER_LONG_PRESS};
use deck_core::edit::{
    drop_into_page, get_app, get_folder, insert_into_folder, merge_into_folder, move_to_dock,
    pin_app_to_dock, remove_item, reorder_in_folder,
};
use deck_core::layout::{pack_page_slots, resolve_drag_intent, DragIntent, SearchMove};
use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};
use deck_core::model::{ItemLocation, Slot};
use deck_core::{Board, Rect};
use smooth_shapes::rect;
use std::time::Instant;

/// A press outside an open drawer may switch tools or dismiss the drawer.
/// Never pass it on to the search results, cards or page controls underneath.
fn outside_drawer(action: Option<HitAction>) -> HitAction {
    match action {
        Some(
            button @ (HitAction::OpenAddDrawer
            | HitAction::OpenBgDrawer
            | HitAction::OpenSettingsDrawer),
        ) => button,
        _ => HitAction::CloseDrawer,
    }
}

fn confirmed_drawer_action(pressed: &HitAction, released: Option<HitAction>) -> Option<HitAction> {
    released.filter(|action| action == pressed)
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

impl HitTarget {
    /// Resolve the identity on both press and release. A badge and its
    /// underlying app are distinct actions, even at the same location.
    fn press(self, board: &deck_core::Board, edit_mode: bool) -> Option<PressKind> {
        let folder_id = |page, slot| get_folder(board, page, slot).map(|f| f.id.clone());
        Some(match self {
            Self::Item {
                loc,
                item_id,
                on_delete_badge,
            } => PressKind::Item {
                loc,
                item_id,
                on_delete_badge: edit_mode && on_delete_badge,
            },
            Self::FolderHeader {
                page,
                slot,
                on_delete,
                on_resize,
            } => PressKind::FolderHeader {
                page,
                slot,
                item_id: folder_id(page, slot)?,
                on_delete,
                on_resize,
            },
            Self::FolderOverflow { page, slot } => PressKind::FolderOverflow {
                page,
                slot,
                item_id: folder_id(page, slot)?,
            },
            Self::FolderEmpty { page, slot } if edit_mode => PressKind::FolderHeader {
                page,
                slot,
                item_id: folder_id(page, slot)?,
                on_delete: false,
                on_resize: false,
            },
            Self::FolderEmpty { .. } => return None,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Landing {
    Grid(usize, usize),
    Folder(usize, usize, usize),
    Dock(usize),
    Taskbar,
}

// Both pointer feedback and release use the edit operations themselves.
// In particular the destination of an insertion is not its pre-drag gap.
fn apply_drop(
    board: &mut Board,
    from: ItemLocation,
    intent: DragIntent,
    dock: bool,
) -> Option<Landing> {
    match intent {
        DragIntent::MergeIntoSlot { page, slot } => {
            let (p, s) = merge_into_folder(board, from, page, slot, "Folder")?;
            Some(Landing::Grid(p, s))
        }
        DragIntent::InsertIntoFolder { page, slot } => {
            let (p, s) = insert_into_folder(board, from, page, slot)?;
            Some(Landing::Grid(p, s))
        }
        DragIntent::DropToDock { index } => {
            if !dock {
                let app = get_app(board, from)?.clone();
                pin_app_to_dock(board, app).then_some(Landing::Taskbar)
            } else if move_to_dock(board, from, index) {
                Some(Landing::Dock(index.min(board.dock.len() - 1)))
            } else {
                None
            }
        }
        DragIntent::ReorderInPage { page, index }
        | DragIntent::ExtractFromFolder { page, index } => {
            let (p, s) = drop_into_page(board, from, page, index)?;
            Some(Landing::Grid(p, s))
        }
        DragIntent::ReorderInFolder { index } => {
            let ItemLocation::FolderItem { page, folder, item } = from else {
                return None;
            };
            reorder_in_folder(board, page, folder, item, index)
                .then_some(Landing::Folder(page, folder, index))
        }
        DragIntent::EdgePageFlip { .. } => None,
    }
}

fn slot_bounds(l: &ScreenLayout, b: &Board, page: usize, slot: usize) -> Option<Rect> {
    let slots = &b.pages.get(page)?.slots;
    let p = pack_page_slots(slots, l.cols, l.rows)
        .into_iter()
        .find(|p| p.slot_idx == slot)?;
    Some(if p.span_w > 1 || p.span_h > 1 {
        l.card_rect(&p)
    } else {
        l.tile_rect_in(l.placed_rect(&p))
    })
}

fn preview_drop(
    l: &ScreenLayout,
    b: &Board,
    from: ItemLocation,
    open: Option<(usize, usize)>,
    intent: DragIntent,
) -> Option<Rect> {
    if let DragIntent::EdgePageFlip { dir } = intent {
        let x = if dir < 0 { 4. } else { l.screen_w - 16. };
        return Some(rect(x, l.screen_h * 0.25, 12., l.screen_h * 0.5));
    }
    let mut after = b.clone();
    let landing = apply_drop(&mut after, from, intent, l.show_dock)?;
    match landing {
        Landing::Grid(p, s) => slot_bounds(l, &after, p, s),
        Landing::Folder(p, f, i) => {
            let folder = get_folder(&after, p, f)?;
            let len = folder.items.len();
            if open == Some((p, f)) {
                Some(l.folder_item_rect(l.folder_modal_rect(len), i, len))
            } else {
                Some(l.card_inner_tile_rect(slot_bounds(l, &after, p, f)?, folder.size, i))
            }
        }
        Landing::Dock(i) => {
            let layout = ScreenLayout::compute_with_spacing(
                l.screen_w,
                l.screen_h,
                ScreenLayoutOptions {
                    cols: l.cols,
                    rows: l.rows,
                    icon_size: b.settings.icon_size,
                    dock_len: after.dock.len(),
                    page_count: after.pages.len(),
                    text_scale: l.typo.text_scale,
                    bottom_inset: l.bottom_inset,
                    show_dock: true,
                    show_close_btn: l.show_close_btn,
                },
                l.spacing_percent,
            );
            Some(layout.dock_hit_rect(i))
        }
        Landing::Taskbar => Some(rect(
            l.screen_w * 0.32,
            l.screen_h - l.bottom_inset - 14.,
            l.screen_w * 0.36,
            12.,
        )),
    }
}

impl DragState {
    pub(super) fn flip_preview(&mut self, pages: usize) -> bool {
        let direction = std::mem::take(&mut self.edge_dir).signum();
        let next = self
            .preview_page
            .saturating_add_signed(direction as isize)
            .min(pages);
        let changed = next != self.preview_page;
        self.preview_page = next;
        self.preview = None;
        changed
    }
}

// Captured coordinates are local physical pixels and may be on another monitor.
fn on_surface(x: i32, y: i32, width: i32, height: i32) -> bool {
    (0..width).contains(&x) && (0..height).contains(&y)
}

impl App {
    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scene.scale, y as f32 / self.scene.scale)
    }

    pub(super) fn on_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        self.last_cursor_dip = (dx, dy);
        let (dw, dh) = self.monitor.dip_size_with_ui(self.board.settings.ui_scale);
        let mx = (dx / dw).clamp(0.0, 1.0);
        let my = (dy / dh).clamp(0.0, 1.0);
        // Lock-free atomic parallax update — zero D2D repaint on mouse move!
        self.scene.bg.set_mouse_norm(mx, my);
        if let Some(menu) = &mut self.context_menu {
            self.dirty |= menu.hover(&self.scene.layout, (dx, dy));
            return;
        }

        if self.dim_drag_origin.is_some() {
            if let Some(sr) = self.scene.drawer_slider() {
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

        if self.drawer.is_some() {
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
                        ..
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
            if !on_surface(x, y, self.monitor.w, self.monitor.h) {
                d.preview = None;
                self.scene.set_focus_bounds(None);
                d.edge_dir = 0;
                kill_timer(self.host, TIMER_EDGE_FLIP);
                self.scene.set_merge_target(None, m);
                return;
            }

            let intent = resolve_drag_intent(
                &self.scene.layout,
                &self.board,
                d.is_folder,
                Some(d.from),
                self.open_folder,
                d.preview_page,
                (dx, dy),
            );
            // Recompute only on a gap/target transition, not on every mouse packet.
            if d.preview.map(|v| v.0) != Some(intent) {
                let marker = if matches!(intent, DragIntent::EdgePageFlip { dir: 1 })
                    && d.preview_page >= self.board.pages.len()
                {
                    None
                } else {
                    preview_drop(
                        &self.scene.layout,
                        &self.board,
                        d.from,
                        self.open_folder,
                        intent,
                    )
                };
                self.scene.set_focus_bounds(marker);
                d.preview = Some((intent, marker));
            }
            match intent {
                DragIntent::EdgePageFlip { dir } => {
                    if d.edge_dir != dir && (dir < 0 || d.preview_page < self.board.pages.len()) {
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
                        .map(|s| self.scene.keys.page(page, slot, s.id()))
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

    pub(super) fn on_press(&mut self, btn: MouseBtn, x: i32, y: i32) {
        if self.dragging.is_some() || self.pending_press.is_some() || self.dim_drag_origin.is_some()
        {
            if btn == MouseBtn::Right {
                self.cancel_drag();
            }
            return;
        }
        self.close_taskbar_popovers();

        let (dx, dy) = self.dip(x, y);
        self.last_cursor_dip = (dx, dy);
        let motion = self.motion();

        // Keep non-left presses, padding and disabled controls from
        // activating a command or falling through to a tile underneath.
        if let Some(menu) = &mut self.context_menu {
            if !menu.press(&self.scene.layout, btn, (dx, dy)) {
                self.dismiss_context();
            }
            self.dirty = true;
            return;
        }

        if btn == MouseBtn::Right {
            if !self.search_query.trim().is_empty()
                || self.drawer.is_some()
                || self.folder_editing_title
                || self.editing_folder_card.is_some()
            {
                return;
            }
            match self.hit_test_board((dx, dy)) {
                Some(HitTarget::Item { loc, .. }) => self.open_item_context_menu(loc, (dx, dy)),
                Some(HitTarget::FolderHeader { page, slot, .. })
                | Some(HitTarget::FolderEmpty { page, slot })
                | Some(HitTarget::FolderOverflow { page, slot }) => {
                    self.open_item_context_menu(ItemLocation::PageSlot { page, slot }, (dx, dy));
                }
                None if self.open_folder.is_some() => return,
                None => {
                    self.context_target = None;
                    self.context_menu = Some(self.scene.context_menu(
                        (dx, dy),
                        vec![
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
                    ));
                    self.dirty = true;
                }
            }
            return;
        }

        if btn != MouseBtn::Left {
            return;
        }

        // Dim scrim slider
        if let Some(sr) = self.scene.drawer_slider() {
            if sr.inset(-4.0, 0.0).contains(dx, dy) {
                self.dim_drag_origin = Some(self.board.background.dim_opacity);
                let frac = ((dx - sr.x) / sr.w.max(1.0)).clamp(0.0, 1.0);
                self.board.background.dim_opacity = frac * 0.78;
                self.scene.bg.set_dim(self.board.background.dim_opacity);
                self.dirty = true;
                return;
            }
        }

        let action = self.hit_ui_action((dx, dy));
        if self.drawer.is_some() && !self.scene.layout.drawer_rect.contains(dx, dy) {
            self.execute_action(outside_drawer(action));
            return;
        }
        if let Some(action) = action {
            self.scene.spawn_bloom(
                rect(dx - 28.0, dy - 28.0, 56.0, 56.0),
                28.0,
                (dx, dy),
                motion,
            );
            self.update_frame_timer();
            if self.drawer.is_some() {
                self.pending_press = Some(PendingPress {
                    kind: PressKind::Drawer { action },
                    start_dip: (dx, dy),
                });
            } else {
                self.execute_action(action);
            }
            return;
        }

        // Inside drawer background swallows clicks
        if self.drawer.is_some() {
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
            if let Some(idx) = self.scene.layout.search_hit(
                self.search_results.len(),
                self.search_selected.unwrap_or_default(),
                dx,
                dy,
            ) {
                self.search_selected = Some(idx);
                self.dirty = true;
                self.pending_press = Some(PendingPress {
                    kind: PressKind::SearchItem { idx },
                    start_dip: (dx, dy),
                });
            }
            return;
        }

        // Commit inline card title edit if user clicked outside
        if self.editing_folder_card.is_some() {
            self.commit_active_title_edit();
            self.dirty = true;
        }

        if let Some(target) = self.hit_test_board((dx, dy)) {
            if let Some(kind) = target.press(&self.board, self.edit_mode) {
                if let PressKind::Item { ref item_id, .. } = kind {
                    self.scene.set_pressed(item_id, true, motion);
                    if !self.edit_mode {
                        set_timer(self.host, TIMER_LONG_PRESS, 450);
                    }
                }
                self.pending_press = Some(PendingPress {
                    kind,
                    start_dip: (dx, dy),
                });
            }
        }
    }

    pub(super) fn on_release(&mut self, btn: MouseBtn, x: i32, y: i32) {
        if btn != MouseBtn::Left {
            return;
        }
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);

        if !on_surface(x, y, self.monitor.w, self.monitor.h) {
            self.cancel_drag();
            return;
        }
        if self.dim_drag_origin.take().is_some() {
            self.save();
            return;
        }

        let (dx, dy) = self.dip(x, y);
        let motion = self.motion();
        if let Some(menu) = &mut self.context_menu {
            if let Some(cmd) = menu.release(&self.scene.layout, (dx, dy)) {
                self.execute_context_cmd(cmd);
            }
            self.dirty = true;
            return;
        }

        if let Some(drag) = self.dragging.take() {
            self.scene.stop_drag_visual(motion);
            self.scene.set_merge_target(None, motion);
            let intent = resolve_drag_intent(
                &self.scene.layout,
                &self.board,
                drag.is_folder,
                Some(drag.from),
                self.open_folder,
                drag.preview_page,
                (dx, dy),
            );
            self.commit_drag(drag, intent);
            self.pending_press = None;
            return;
        }

        let Some(p) = self.pending_press.take() else {
            return;
        };

        if let PressKind::Item { ref item_id, .. } = p.kind {
            self.scene.set_pressed(item_id, false, motion);
        }
        if !matches!(
            p.kind,
            PressKind::SearchItem { .. } | PressKind::Drawer { .. }
        ) {
            let released = self
                .hit_test_board((dx, dy))
                .and_then(|t| t.press(&self.board, self.edit_mode));
            if released.as_ref() != Some(&p.kind) {
                return;
            }
        }
        match p.kind {
            PressKind::Drawer { action } => {
                if self.drawer.is_some() && self.scene.layout.drawer_rect.contains(dx, dy) {
                    if let Some(confirmed) =
                        confirmed_drawer_action(&action, self.scene.drawer_action((dx, dy)))
                    {
                        self.execute_action(confirmed);
                    }
                }
            }
            PressKind::SearchItem { idx } => {
                if self.search_active()
                    && self.scene.layout.search_hit(
                        self.search_results.len(),
                        self.search_selected.unwrap_or_default(),
                        dx,
                        dy,
                    ) == Some(idx)
                {
                    let res = self.search_results[idx].clone();
                    self.launch_and_maybe_demote(&res.item);
                }
            }
            PressKind::FolderOverflow { page, slot, .. } => {
                self.show_folder(page, slot);
            }
            PressKind::FolderHeader {
                page,
                slot,
                on_delete,
                on_resize,
                ..
            } => {
                if self.edit_mode && on_delete {
                    remove_item(&mut self.board, ItemLocation::PageSlot { page, slot });
                    self.save();
                    self.dirty = true;
                } else if self.edit_mode && on_resize {
                    if let Some(folder) = get_folder(&self.board, page, slot) {
                        self.resize_folder_card(page, slot, folder.size.next());
                    }
                } else if self.edit_mode {
                    if let Some(f) = get_folder(&self.board, page, slot) {
                        self.editing_folder_card = Some((page, slot));
                        self.folder_title_draft = f.name.clone();
                        self.dirty = true;
                    }
                } else {
                    self.show_folder(page, slot);
                }
            }
            PressKind::Item {
                loc,
                item_id,
                on_delete_badge,
            } => {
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
                                self.show_folder(page, slot);
                            }
                            Some(Slot::App(app)) => {
                                self.scene.trigger_hop(&item_id, motion);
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
                            self.scene.trigger_hop(&item_id, motion);
                            self.launch_and_maybe_demote(&app);
                        }
                    }
                    ItemLocation::Dock { index } => {
                        if let Some(app) = self.board.dock.get(index).cloned() {
                            self.scene.trigger_hop(&item_id, motion);
                            self.launch_and_maybe_demote(&app);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn begin_drag(&mut self, loc: ItemLocation, cursor_dip: (f32, f32)) {
        let Some(slot) = self.slot_copy_at(loc) else {
            return;
        };
        kill_timer(self.host, TIMER_LONG_PRESS);
        self.clear_press();
        let item_id = self
            .scene
            .keys
            .key(loc, slot.id(), self.open_folder.is_some());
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
            preview_page: self.current_page,
            preview: None,
        });
        self.dirty = true;
    }

    fn clear_press(&mut self) {
        if let Some(PendingPress {
            kind: PressKind::Item { item_id, .. },
            ..
        }) = self.pending_press.take()
        {
            self.scene.set_pressed(&item_id, false, self.motion());
        }
    }

    pub(super) fn cancel_drag(&mut self) {
        kill_timer(self.host, TIMER_LONG_PRESS);
        kill_timer(self.host, TIMER_EDGE_FLIP);
        crate::window::release_desktop_capture();
        if let Some(menu) = &mut self.context_menu {
            menu.cancel();
        }
        self.clear_press();
        if self.dragging.take().is_some() {
            let m = self.motion();
            self.scene.stop_drag_visual(m);
            self.scene.set_merge_target(None, m);
            self.dirty = true;
        }
        if let Some(original) = self.dim_drag_origin.take() {
            self.board.background.dim_opacity = original;
            self.scene.bg.set_dim(original);
            self.dirty = true;
        }
    }

    fn commit_drag(&mut self, drag: DragState, intent: DragIntent) {
        let motion = self.motion();
        if let Some(landing) = apply_drop(&mut self.board, drag.from, intent, self.scene.show_dock)
        {
            let dock_changed = matches!(drag.from, ItemLocation::Dock { .. })
                || matches!(landing, Landing::Dock(_) | Landing::Taskbar);
            if let Landing::Grid(page, _) = landing {
                self.current_page = page;
                self.open_folder = None;
            }
            self.save();
            self.scene.trigger_bounce(&drag.item_id, motion);
            if dock_changed {
                self.refresh_windows();
                self.taskbar_dirty = true;
            }
        }
        self.dirty = true;
    }

    pub(super) fn on_wheel(&mut self, delta: i32, _horizontal: bool) {
        if let Some(menu) = &mut self.context_menu {
            if delta != 0 {
                menu.navigate(
                    &self.scene.layout,
                    SearchMove::Page(if delta > 0 { -1 } else { 1 }),
                );
                self.dirty = true;
            }
            return;
        }
        self.cancel_search_press();
        if self.dragging.is_some() || self.pending_press.is_some() || self.dim_drag_origin.is_some()
        {
            return;
        }
        if self.drawer.is_some() {
            if delta == 0
                || !self
                    .scene
                    .layout
                    .drawer_rect
                    .contains(self.last_cursor_dip.0, self.last_cursor_dip.1)
            {
                return;
            }
            if matches!(self.drawer, Some(DrawerMode::AddApp { .. })) {
                self.step_catalog(if delta > 0 { -1 } else { 1 });
                return;
            }
            let step = if delta > 0 { -48.0 } else { 48.0 };
            let next = (self.drawer_scroll + step).clamp(0.0, self.scene.drawer_max_scroll());
            if (next - self.drawer_scroll).abs() > 0.5 {
                self.drawer_scroll = next;
                self.dirty = true;
            }
            return;
        }
        if self.open_folder.is_some() {
            if self.drawer.is_none() && self.context_menu.is_none() && delta != 0 {
                self.step_folder(if delta > 0 { -1 } else { 1 });
            }
            return;
        }
        if !self.search_query.trim().is_empty() {
            if delta != 0 {
                self.move_search(SearchMove::Page(if delta > 0 { -1 } else { 1 }));
            }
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

    fn hit_ui_action(&self, pt: (f32, f32)) -> Option<HitAction> {
        if self.drawer.is_some() && self.scene.layout.drawer_rect.contains(pt.0, pt.1) {
            return self.scene.drawer_action(pt);
        }
        for hz in self.scene.hits.iter().rev() {
            if hz.rect.contains(pt.0, pt.1) {
                return Some(hz.action.clone());
            }
        }
        None
    }

    fn hit_test_board(&self, pt: (f32, f32)) -> Option<HitTarget> {
        if !self.search_query.trim().is_empty() {
            return None;
        }
        let l = &self.scene.layout;

        // Open folder modal takes top priority.
        if let Some((fp, fs)) = self.open_folder {
            if let Some(f) = get_folder(&self.board, fp, fs) {
                let modal = l.folder_modal_rect(f.items.len());
                let page = l.folder_page(f.items.len(), self.folder_page);
                for i in page.items {
                    let item = &f.items[i];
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
                            item_id: self.scene.keys.key(
                                ItemLocation::FolderItem {
                                    page: fp,
                                    folder: fs,
                                    item: i,
                                },
                                &item.id,
                                true,
                            ),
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
                if l.dock_hit_rect(i).contains(pt.0, pt.1) {
                    let del_hit = (pt.0 - (r.x + 8.0)).hypot(pt.1 - (r.y + 8.0)) <= 12.0;
                    return Some(HitTarget::Item {
                        loc: ItemLocation::Dock { index: i },
                        item_id: self.scene.keys.key(
                            ItemLocation::Dock { index: i },
                            &item.id,
                            false,
                        ),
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
                                    item_id: self.scene.keys.key(
                                        ItemLocation::FolderItem {
                                            page: self.current_page,
                                            folder: p.slot_idx,
                                            item: idx,
                                        },
                                        &folder.items[idx].id,
                                        false,
                                    ),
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
                                item_id: self.scene.keys.page(
                                    self.current_page,
                                    p.slot_idx,
                                    slot.id(),
                                ),
                                on_delete_badge: del_hit,
                            });
                        }
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::edit::add_empty_page;
    use deck_core::Board;
    fn app(id: &str) -> deck_core::AppItem {
        deck_core::AppItem {
            id: id.into(),
            name: id.into(),
            target: deck_core::AppTarget::ShellApp { aumid: id.into() },
            icon_path: None,
            accent_hex: None,
        }
    }

    #[test]
    fn preview_reuses_the_real_gap_without_mutating_or_marking_no_ops() {
        let mut b = Board::default();
        b.pages[0].slots = vec![
            Slot::App(app("a")),
            Slot::App(app("b")),
            Slot::App(app("c")),
        ];
        let l = ScreenLayout::compute(
            1366.,
            768.,
            b.settings.cols,
            b.settings.rows,
            b.settings.icon_size,
            0,
            1,
        );
        let from = ItemLocation::PageSlot { page: 0, slot: 0 };
        let intent = DragIntent::ReorderInPage { page: 0, index: 3 };
        let before = b.clone();
        let marker = preview_drop(&l, &b, from, None, intent).unwrap();
        assert_eq!(marker, slot_bounds(&l, &b, 0, 2).unwrap());
        assert_eq!(
            preview_drop(
                &l,
                &b,
                from,
                None,
                DragIntent::ReorderInPage { page: 0, index: 1 }
            ),
            None
        );
        assert_eq!(
            preview_drop(
                &l,
                &b,
                from,
                None,
                DragIntent::MergeIntoSlot { page: 0, slot: 0 }
            ),
            None
        );
        assert_eq!(before, b);
        assert_eq!(
            apply_drop(&mut b, from, intent, true),
            Some(Landing::Grid(0, 2))
        );
        assert_eq!(b.pages[0].slots[2].id(), "a");
    }

    #[test]
    fn preview_suppresses_rejected_pins_and_tracks_folder_pages() {
        use deck_core::{FolderItem, FolderSize};
        let mut b = Board::default();
        b.pages[0].slots.push(Slot::Folder(FolderItem {
            id: "test".into(),
            name: "folder".into(),
            size: FolderSize::Medium,
            items: (0..120).map(|i| app(&i.to_string())).collect(),
        }));
        b.dock.push(app("119"));
        let from = ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item: 119,
        };
        let l = ScreenLayout::compute(1024., 768., 6, 4, 64., 1, 1);
        let before = b.clone();
        let dock = DragIntent::DropToDock { index: 1 };
        assert_eq!(preview_drop(&l, &b, from, None, dock), None);
        let folder = DragIntent::ReorderInFolder { index: 118 };
        let marker = preview_drop(&l, &b, from, Some((0, 0)), folder);
        assert_eq!(
            marker,
            Some(l.folder_item_rect(l.folder_modal_rect(120), 118, 120))
        );
        let extract = DragIntent::ExtractFromFolder { page: 1, index: 0 };
        assert!(preview_drop(&l, &b, from, Some((0, 0)), extract).is_some());
        assert_eq!(b, before);
        assert_eq!(
            apply_drop(&mut b, from, extract, true),
            Some(Landing::Grid(1, 0))
        );
    }

    #[test]
    fn edge_hover_previews_one_page_without_touching_real_pages() {
        let mut b = Board::default();
        add_empty_page(&mut b);
        let original = b.clone();
        let mut drag = DragState {
            from: ItemLocation::Dock { index: 0 },
            item_id: "test".into(),
            is_folder: false,
            last_x: 10.,
            last_time: Instant::now(),
            edge_dir: 1,
            preview_page: 0,
            preview: None,
        };
        assert!(drag.flip_preview(b.pages.len()));
        assert_eq!(drag.preview_page, 1);
        // A stale timer with no new edge direction cannot turn again.
        assert!(!drag.flip_preview(b.pages.len()));
        for _ in 0..50 {
            drag.edge_dir = 1;
            drag.flip_preview(b.pages.len());
            assert_eq!(drag.preview_page, b.pages.len());
        }
        for _ in 0..50 {
            drag.edge_dir = -1;
            drag.flip_preview(b.pages.len());
        }
        assert_eq!(drag.preview_page, 0);
        assert_eq!(b, original);
    }

    #[test]
    fn captured_pointer_on_a_neighbor_is_not_a_desktop_drop() {
        for (x, y, inside) in [
            (0, 0, true),
            (1919, 1079, true),
            (-1, 40, false),
            (1920, 40, false),
            (300, -1, false),
            (0, 1080, false),
        ] {
            assert_eq!(on_surface(x, y, 1920, 1080), inside);
        }
    }

    #[test]
    fn a_release_must_match_the_original_item_and_action() {
        let board = Board::default();
        let target = |slot, id: &str, delete| {
            HitTarget::Item {
                loc: ItemLocation::PageSlot { page: 0, slot },
                item_id: id.into(),
                on_delete_badge: delete,
            }
            .press(&board, true)
        };
        let pressed = target(0, "a", true);
        assert_eq!(pressed, target(0, "a", true));
        assert_ne!(pressed, target(0, "a", false));
        assert_ne!(pressed, target(0, "b", true));
        assert_ne!(pressed, target(1, "a", true));
        assert_ne!(pressed, None);
        let normal = HitTarget::Item {
            loc: ItemLocation::Dock { index: 1 },
            item_id: "a".into(),
            on_delete_badge: true,
        }
        .press(&board, false);
        assert!(matches!(
            normal,
            Some(PressKind::Item {
                on_delete_badge: false,
                ..
            })
        ));
    }

    #[test]
    fn card_replacement_or_resize_control_cannot_confirm_a_delete() {
        use deck_core::edit::create_empty_folder;
        use deck_core::{FolderSize, Slot};
        let mut board = Board::default();
        create_empty_folder(&mut board, 0, "first", FolderSize::Medium);
        let header = |delete, resize| HitTarget::FolderHeader {
            page: 0,
            slot: 0,
            on_delete: delete,
            on_resize: resize,
        };
        let pressed = header(true, false).press(&board, true);
        assert!(pressed.is_some());
        assert_ne!(pressed, header(false, true).press(&board, true));
        let Slot::Folder(f) = &mut board.pages[0].slots[0] else {
            panic!()
        };
        f.id = "second".into();
        assert_ne!(pressed, header(true, false).press(&board, true));
        board.pages[0].slots.clear();
        assert_eq!(header(true, false).press(&board, true), None);
    }

    #[test]
    fn outside_press_switches_drawers_or_dismisses_without_touching_underlying_controls() {
        for button in [
            HitAction::OpenAddDrawer,
            HitAction::OpenSettingsDrawer,
            HitAction::OpenBgDrawer,
        ] {
            assert_eq!(outside_drawer(Some(button.clone())), button);
        }
        for under in [
            HitAction::SelectPage(3),
            HitAction::ClearSearch,
            HitAction::StepFolder(1),
            HitAction::ToggleEdit,
            HitAction::SaveItemEdit,
            HitAction::DeleteEditingItem,
        ] {
            assert_eq!(outside_drawer(Some(under)), HitAction::CloseDrawer);
        }
        assert_eq!(outside_drawer(None), HitAction::CloseDrawer);
    }

    #[test]
    fn drawer_release_requires_the_same_control_and_payload() {
        let commands = [
            HitAction::DeleteEditingItem,
            HitAction::SaveItemEdit,
            HitAction::RestoreNativeShell,
            HitAction::ToggleStartup,
            HitAction::DeleteCustomBg("one".into()),
            HitAction::DeleteCustomBg("two".into()),
            HitAction::SetUiScale(1.0),
            HitAction::SetUiScale(1.25),
            HitAction::AddCatalogApp(1),
            HitAction::AddCatalogApp(101),
        ];
        for pressed in &commands {
            assert!(confirmed_drawer_action(pressed, None).is_none());
            for released in &commands {
                let result = confirmed_drawer_action(pressed, Some(released.clone()));
                assert_eq!(result.as_ref(), (pressed == released).then_some(pressed));
            }
        }
    }
}
