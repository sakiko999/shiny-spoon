use crate::model::{Board, Slot};
use smooth_shapes::{rect, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenLayout {
    pub screen_w: f32,
    pub screen_h: f32,
    pub cols: usize,
    pub rows: usize,
    pub icon_size: f32,
    pub page_count: usize,
    pub dock_len: usize,

    pub top_bar: Rect,
    pub search_pill: Rect,
    pub edit_btn: Rect,
    pub add_btn: Rect,
    pub bg_btn: Rect,
    pub settings_btn: Rect,

    pub grid_bounds: Rect,
    pub cell_w: f32,
    pub cell_h: f32,

    pub dots_pill: Rect,
    pub dock_pill: Rect,
    pub dock_icon_size: f32,
    pub dock_step: f32,

    pub search_grid_bounds: Rect,
    pub drawer_rect: Rect,
}

impl ScreenLayout {
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        screen_w: f32,
        screen_h: f32,
        cols: usize,
        rows: usize,
        icon_size: f32,
        dock_len: usize,
        page_count: usize,
    ) -> Self {
        let cols = cols.clamp(4, 10);
        let rows = rows.clamp(3, 7);
        let page_count = page_count.max(1);
        let screen_w = screen_w.max(640.0);
        let screen_h = screen_h.max(480.0);

        let side_pad = (screen_w * 0.045).clamp(24.0, 72.0);
        let top_y = (screen_h * 0.032).clamp(18.0, 34.0);
        let bar_h = 44.0;
        let top_bar = rect(side_pad, top_y, screen_w - side_pad * 2.0, bar_h);

        let search_w = (screen_w * 0.30).clamp(260.0, 440.0);
        let search_pill = rect((screen_w - search_w) * 0.5, top_y, search_w, bar_h);

        let btn_gap = 10.0;
        let settings_w = 44.0;
        let bg_w = 44.0;
        let add_w = 80.0;
        let edit_w = 78.0;

        let right = screen_w - side_pad;
        let settings_btn = rect(right - settings_w, top_y, settings_w, bar_h);
        let bg_btn = rect(settings_btn.x - btn_gap - bg_w, top_y, bg_w, bar_h);
        let add_btn = rect(bg_btn.x - btn_gap - add_w, top_y, add_w, bar_h);
        let edit_btn = rect(add_btn.x - btn_gap - edit_w, top_y, edit_w, bar_h);

        // Dock at bottom
        let dock_icon_size = (icon_size * 0.90).clamp(48.0, 72.0);
        let dock_pad_x = 22.0;
        let dock_pad_y = 14.0;
        let dock_gap = 16.0;
        let dock_step = dock_icon_size + dock_gap;
        let shown_dock = dock_len.max(1);
        let dock_w = (shown_dock as f32 * dock_icon_size
            + (shown_dock.saturating_sub(1)) as f32 * dock_gap
            + dock_pad_x * 2.0)
            .min(screen_w - side_pad * 2.0);
        let dock_h = dock_icon_size + dock_pad_y * 2.0;
        let dock_bottom_margin = (screen_h * 0.028).clamp(16.0, 34.0);
        let dock_pill = rect(
            (screen_w - dock_w) * 0.5,
            screen_h - dock_bottom_margin - dock_h,
            dock_w,
            dock_h,
        );

        // Dots capsule above dock
        let dot_pitch = 16.0;
        let dots_w = (page_count as f32 * dot_pitch + 24.0).max(52.0);
        let dots_h = 26.0;
        let dots_pill = rect(
            (screen_w - dots_w) * 0.5,
            dock_pill.y - 16.0 - dots_h,
            dots_w,
            dots_h,
        );

        // Grid bounds between top bar and dots
        let grid_top = top_bar.bottom() + (screen_h * 0.038).clamp(20.0, 48.0);
        let grid_bottom = dots_pill.y - (screen_h * 0.022).clamp(12.0, 28.0);
        let max_grid_w = (cols as f32 * (icon_size + 92.0)).min(screen_w - side_pad * 2.4);
        let avail_h = (grid_bottom - grid_top).max(220.0);
        let max_grid_h = (rows as f32 * (icon_size + 78.0)).min(avail_h);

        let grid_w = max_grid_w.max(cols as f32 * (icon_size + 28.0));
        let grid_h = max_grid_h.max(rows as f32 * (icon_size + 28.0));
        let grid_bounds = rect(
            (screen_w - grid_w) * 0.5,
            grid_top + (avail_h - grid_h) * 0.5,
            grid_w,
            grid_h,
        );
        let cell_w = grid_bounds.w / cols as f32;
        let cell_h = grid_bounds.h / rows as f32;

        let search_w_grid = (screen_w * 0.68).clamp(520.0, 960.0).min(screen_w - 64.0);
        let search_grid_bounds = rect(
            (screen_w - search_w_grid) * 0.5,
            top_bar.bottom() + 28.0,
            search_w_grid,
            (dock_pill.y - top_bar.bottom() - 56.0).max(200.0),
        );

        let drawer_w = 384.0f32.min(screen_w - 32.0);
        let drawer_h = (screen_h - top_bar.bottom() - 40.0).max(360.0);
        let drawer_rect = rect(
            screen_w - drawer_w - 20.0,
            top_bar.bottom() + 14.0,
            drawer_w,
            drawer_h,
        );

        Self {
            screen_w,
            screen_h,
            cols,
            rows,
            icon_size,
            page_count,
            dock_len,
            top_bar,
            search_pill,
            edit_btn,
            add_btn,
            bg_btn,
            settings_btn,
            grid_bounds,
            cell_w,
            cell_h,
            dots_pill,
            dock_pill,
            dock_icon_size,
            dock_step,
            search_grid_bounds,
            drawer_rect,
        }
    }

    /// Cell rectangle for slot `index` inside page 0's local coordinates (screen space).
    pub fn slot_rect(&self, index: usize) -> Rect {
        let col = index % self.cols;
        let row = index / self.cols;
        rect(
            self.grid_bounds.x + col as f32 * self.cell_w,
            self.grid_bounds.y + row as f32 * self.cell_h,
            self.cell_w,
            self.cell_h,
        )
    }

    /// Visual tile rect (icon + label) centered inside a grid cell.
    pub fn tile_rect(&self, index: usize) -> Rect {
        let cell = self.slot_rect(index);
        let w = (self.icon_size + 44.0).min(cell.w - 4.0);
        let h = (self.icon_size + 36.0).min(cell.h - 2.0);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    /// Icon squircle rect inside a grid cell.
    pub fn slot_icon_rect(&self, index: usize) -> Rect {
        let tile = self.tile_rect(index);
        rect(
            tile.cx() - self.icon_size * 0.5,
            tile.y + 8.0,
            self.icon_size,
            self.icon_size,
        )
    }

    /// Rectangle of page dot `page`.
    pub fn dot_rect(&self, page: usize) -> Rect {
        let pitch = 16.0;
        let total = self.page_count as f32 * pitch;
        let start_x = self.dots_pill.cx() - total * 0.5;
        rect(start_x + page as f32 * pitch, self.dots_pill.y, pitch, self.dots_pill.h)
    }

    /// Icon rect for dock item `index` (when dock has `self.dock_len` items).
    pub fn dock_slot_rect(&self, index: usize) -> Rect {
        let n = self.dock_len.max(1);
        let gap = self.dock_step - self.dock_icon_size;
        let total = n as f32 * self.dock_icon_size + (n - 1) as f32 * gap;
        let start_x = self.dock_pill.cx() - total * 0.5;
        let y = self.dock_pill.cy() - self.dock_icon_size * 0.5;
        rect(
            start_x + index as f32 * self.dock_step,
            y,
            self.dock_icon_size,
            self.dock_icon_size,
        )
    }

    /// Expanded folder modal rectangle centered on screen.
    pub fn folder_modal_rect(&self, item_count: usize) -> Rect {
        let fcols = self.folder_cols(item_count);
        let frows = (item_count.max(1).div_ceil(fcols)).clamp(2, 4);
        let cell_w = self.icon_size + 52.0;
        let cell_h = self.icon_size + 46.0;
        let pad_x = 34.0;
        let top_header = 82.0;
        let pad_bottom = 28.0;
        let w = (fcols as f32 * cell_w + pad_x * 2.0).min(self.screen_w - 64.0);
        let h = (top_header + frows as f32 * cell_h + pad_bottom).min(self.screen_h - 120.0);
        rect(
            (self.screen_w - w) * 0.5,
            (self.screen_h - h) * 0.46,
            w,
            h,
        )
    }

    pub fn folder_cols(&self, item_count: usize) -> usize {
        if item_count <= 9 {
            3
        } else {
            4
        }
    }

    pub fn folder_title_rect(&self, modal: Rect) -> Rect {
        rect(modal.x + 28.0, modal.y + 20.0, modal.w - 56.0, 44.0)
    }

    pub fn folder_item_rect(&self, modal: Rect, index: usize, item_count: usize) -> Rect {
        let fcols = self.folder_cols(item_count);
        let frows = item_count.max(1).div_ceil(fcols).clamp(2, 4);
        let area = rect(modal.x + 34.0, modal.y + 82.0, modal.w - 68.0, modal.h - 110.0);
        let cw = area.w / fcols as f32;
        let ch = area.h / frows as f32;
        let col = index % fcols;
        let row = index / fcols;
        let w = (self.icon_size + 42.0).min(cw - 4.0);
        let h = (self.icon_size + 36.0).min(ch - 2.0);
        let cell = rect(area.x + col as f32 * cw, area.y + row as f32 * ch, cw, ch);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    /// Computes tile rect inside the search results grid.
    pub fn search_tile_rect(&self, index: usize) -> Rect {
        let cols = (self.search_grid_bounds.w / (self.icon_size + 56.0)).floor() as usize;
        let cols = cols.clamp(4, 8);
        let cw = self.search_grid_bounds.w / cols as f32;
        let ch = self.icon_size + 52.0;
        let col = index % cols;
        let row = index / cols;
        let cell = rect(
            self.search_grid_bounds.x + col as f32 * cw,
            self.search_grid_bounds.y + row as f32 * ch,
            cw,
            ch,
        );
        let w = (self.icon_size + 44.0).min(cw - 4.0);
        let h = (self.icon_size + 38.0).min(ch - 2.0);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    pub fn edge_flip_dir(&self, x: f32) -> Option<i32> {
        if x <= 48.0 {
            Some(-1)
        } else if x >= self.screen_w - 48.0 {
            Some(1)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragIntent {
    EdgePageFlip { dir: i32 },
    DropToDock { index: usize },
    MergeIntoSlot { page: usize, slot: usize },
    InsertIntoFolder { page: usize, slot: usize },
    ReorderInPage { page: usize, index: usize },
    ReorderInFolder { index: usize },
    ExtractFromFolder { page: usize, index: usize },
}

pub fn resolve_drag_intent(
    layout: &ScreenLayout,
    board: &Board,
    dragging_is_folder: bool,
    open_folder: Option<(usize, usize)>,
    current_page: usize,
    cursor: (f32, f32),
) -> DragIntent {
    let (cx, cy) = cursor;

    // If a folder modal is open, prioritize interactions inside vs extracting outside it.
    if let Some((fp, fs)) = open_folder {
        let count = match board.pages.get(fp).and_then(|p| p.slots.get(fs)) {
            Some(Slot::Folder(f)) => f.items.len(),
            _ => 0,
        };
        let modal = layout.folder_modal_rect(count);
        if modal.inset(-12.0, -12.0).contains(cx, cy) {
            let mut best = count.saturating_sub(1);
            let mut best_d = f32::MAX;
            for i in 0..count.max(1) {
                let r = layout.folder_item_rect(modal, i, count.max(1));
                let d = (cx - r.cx()).hypot(cy - r.cy());
                if d < best_d {
                    best_d = d;
                    best = i;
                }
            }
            return DragIntent::ReorderInFolder { index: best };
        }
        let dest_idx = nearest_page_insert_index(layout, board, current_page, cursor);
        return DragIntent::ExtractFromFolder {
            page: current_page,
            index: dest_idx,
        };
    }

    // Edge flip check (only when not hovering dock)
    if cy < layout.dock_pill.y - 10.0 {
        if let Some(dir) = layout.edge_flip_dir(cx) {
            if dir < 0 && current_page > 0 {
                return DragIntent::EdgePageFlip { dir };
            }
            if dir > 0 {
                return DragIntent::EdgePageFlip { dir };
            }
        }
    }

    // Dock drop (folders cannot enter the dock)
    let dock_zone = layout.dock_pill.inset(-28.0, -18.0);
    if !dragging_is_folder && dock_zone.contains(cx, cy) {
        let n = board.dock.len();
        let mut insert_at = n;
        for i in 0..n {
            let r = layout.dock_slot_rect(i);
            if cx < r.cx() {
                insert_at = i;
                break;
            }
        }
        return DragIntent::DropToDock { index: insert_at };
    }

    // Hovering inner center of a slot on current page -> merge / insert into folder
    if let Some(page) = board.pages.get(current_page) {
        for (slot_idx, slot) in page.slots.iter().enumerate() {
            let icon = layout.slot_icon_rect(slot_idx);
            let dist = (cx - icon.cx()).hypot(cy - icon.cy());
            if !dragging_is_folder {
                let ratio = if slot.is_folder() { 0.60 } else { 0.52 };
                if dist <= layout.icon_size * ratio {
                    return if slot.is_folder() {
                        DragIntent::InsertIntoFolder {
                            page: current_page,
                            slot: slot_idx,
                        }
                    } else {
                        DragIntent::MergeIntoSlot {
                            page: current_page,
                            slot: slot_idx,
                        }
                    };
                }
            }
        }
    }

    let index = nearest_page_insert_index(layout, board, current_page, cursor);
    DragIntent::ReorderInPage {
        page: current_page,
        index,
    }
}

fn nearest_page_insert_index(
    layout: &ScreenLayout,
    board: &Board,
    page_idx: usize,
    cursor: (f32, f32),
) -> usize {
    let (cx, cy) = cursor;
    let count = board.pages.get(page_idx).map_or(0, |p| p.slots.len());
    if count == 0 {
        return 0;
    }
    let col = ((cx - layout.grid_bounds.x) / layout.cell_w)
        .floor()
        .clamp(0.0, (layout.cols - 1) as f32) as usize;
    let row = ((cy - layout.grid_bounds.y) / layout.cell_h)
        .floor()
        .clamp(0.0, (layout.rows - 1) as f32) as usize;
    let idx = row * layout.cols + col;
    idx.min(count)
}
