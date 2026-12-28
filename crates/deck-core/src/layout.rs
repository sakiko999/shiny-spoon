use crate::model::{Board, FolderSize, ItemLocation, Slot};
use smooth_shapes::{rect, Rect};

/// Placement of a `Slot` (1×1 app or multi-cell folder card) inside a page's Bento grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedSlot {
    pub slot_idx: usize,
    pub col: usize,
    pub row: usize,
    pub span_w: usize,
    pub span_h: usize,
}

/// Pack page slots row-major into a `cols × rows` grid without overlaps.
/// Automatically extends rows if slots overflow the nominal page row count so nothing disappears.
pub fn pack_page_slots(slots: &[Slot], cols: usize, rows: usize) -> Vec<PlacedSlot> {
    let cols = cols.max(1);
    let mut occupied: Vec<Vec<bool>> = vec![vec![false; cols]; rows.max(1)];
    let mut out = Vec::with_capacity(slots.len());

    for (slot_idx, slot) in slots.iter().enumerate() {
        let (raw_w, raw_h) = slot.span();
        let sw = raw_w.clamp(1, cols);
        let sh = raw_h.max(1);

        let mut placed = None;
        let mut r = 0usize;
        while placed.is_none() {
            while occupied.len() < r + sh {
                occupied.push(vec![false; cols]);
            }
            for c in 0..=(cols - sw) {
                let mut free = true;
                'check: for dr in 0..sh {
                    for dc in 0..sw {
                        if occupied[r + dr][c + dc] {
                            free = false;
                            break 'check;
                        }
                    }
                }
                if free {
                    for dr in 0..sh {
                        for dc in 0..sw {
                            occupied[r + dr][c + dc] = true;
                        }
                    }
                    placed = Some(PlacedSlot {
                        slot_idx,
                        col: c,
                        row: r,
                        span_w: sw,
                        span_h: sh,
                    });
                    break;
                }
            }
            r += 1;
        }
        out.push(placed.unwrap());
    }
    out
}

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
    pub close_btn: Rect,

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
        let cols = cols.clamp(4, 12);
        let rows = rows.clamp(3, 8);
        let page_count = page_count.max(1);
        let screen_w = screen_w.max(640.0);
        let screen_h = screen_h.max(460.0);

        let side_pad = (screen_w * 0.036).clamp(16.0, 56.0);
        let top_y = (screen_h * 0.024).clamp(12.0, 26.0);
        let bar_h = if screen_h < 600.0 { 38.0 } else { 42.0 };
        let top_bar = rect(side_pad, top_y, screen_w - side_pad * 2.0, bar_h);

        let btn_gap = 8.0;
        let icon_btn_w = bar_h;
        let close_w = icon_btn_w;
        let settings_w = icon_btn_w;
        let bg_w = icon_btn_w;
        let add_w = if screen_w < 980.0 { 66.0 } else { 76.0 };
        let edit_w = if screen_w < 980.0 { 64.0 } else { 74.0 };

        let right = screen_w - side_pad;
        let close_btn = rect(right - close_w, top_y, close_w, bar_h);
        let settings_btn = rect(close_btn.x - btn_gap - settings_w, top_y, settings_w, bar_h);
        let bg_btn = rect(settings_btn.x - btn_gap - bg_w, top_y, bg_w, bar_h);
        let add_btn = rect(bg_btn.x - btn_gap - add_w, top_y, add_w, bar_h);
        let edit_btn = rect(add_btn.x - btn_gap - edit_w, top_y, edit_w, bar_h);

        let max_search_w = (edit_btn.x - side_pad - 20.0).max(160.0);
        let search_w = (screen_w * 0.28).clamp(200.0, 400.0).min(max_search_w);
        let search_x = ((screen_w - search_w) * 0.5)
            .min(edit_btn.x - 14.0 - search_w)
            .max(side_pad);
        let search_pill = rect(search_x, top_y, search_w, bar_h);

        // Dock at bottom (scales gracefully for compact DIP heights such as 1080p @ 200%).
        let compact_h = screen_h < 620.0;
        let dock_icon_size = (icon_size * if compact_h { 0.80 } else { 0.90 }).clamp(38.0, 62.0);
        let dock_pad_x = if compact_h { 14.0 } else { 18.0 };
        let dock_pad_y = if compact_h { 8.0 } else { 11.0 };
        let dock_gap = if compact_h { 10.0 } else { 14.0 };
        let dock_step = dock_icon_size + dock_gap;
        let shown_dock = dock_len.max(1);
        let dock_w = (shown_dock as f32 * dock_icon_size
            + (shown_dock.saturating_sub(1)) as f32 * dock_gap
            + dock_pad_x * 2.0)
            .min(screen_w - side_pad * 2.0);
        let dock_h = dock_icon_size + dock_pad_y * 2.0;
        let dock_bottom_margin = (screen_h * 0.020).clamp(10.0, 24.0);
        let dock_pill = rect(
            (screen_w - dock_w) * 0.5,
            screen_h - dock_bottom_margin - dock_h,
            dock_w,
            dock_h,
        );

        // Dots capsule above dock
        let dot_pitch = 16.0;
        let dots_w = (page_count as f32 * dot_pitch + 24.0).max(52.0);
        let dots_h = if compact_h { 20.0 } else { 24.0 };
        let dots_gap = if compact_h { 8.0 } else { 12.0 };
        let dots_pill = rect(
            (screen_w - dots_w) * 0.5,
            dock_pill.y - dots_gap - dots_h,
            dots_w,
            dots_h,
        );

        // Grid bounds strictly bounded between top bar and dots capsule.
        let grid_top = top_bar.bottom() + (screen_h * 0.022).clamp(10.0, 26.0);
        let grid_bottom = dots_pill.y - (screen_h * 0.014).clamp(8.0, 18.0);
        let avail_w = (screen_w - side_pad * 2.0).max(cols as f32 * 64.0);
        let avail_h = (grid_bottom - grid_top).max(rows as f32 * 64.0);

        let grid_w = avail_w.min(cols as f32 * 190.0);
        let grid_h = avail_h.min(rows as f32 * 172.0);
        let grid_bounds = rect(
            (screen_w - grid_w) * 0.5,
            grid_top + ((avail_h - grid_h) * 0.5).max(0.0),
            grid_w,
            grid_h,
        );
        let cell_w = grid_bounds.w / cols as f32;
        let cell_h = grid_bounds.h / rows as f32;

        // Adapt effective icon size down slightly on compact DIP heights so tiles never clip.
        let eff_icon = icon_size
            .min((cell_w - 28.0).max(32.0))
            .min((cell_h - 36.0).max(32.0))
            .clamp(32.0, 88.0);

        let search_w_grid = (screen_w * 0.72).clamp(480.0, 1020.0).min(screen_w - 40.0);
        let search_grid_bounds = rect(
            (screen_w - search_w_grid) * 0.5,
            top_bar.bottom() + 20.0,
            search_w_grid,
            (dock_pill.y - top_bar.bottom() - 40.0).max(160.0),
        );

        let drawer_w = 388.0f32.min(screen_w - 28.0);
        let drawer_h = (screen_h - top_bar.bottom() - 28.0).max(300.0);
        let drawer_rect = rect(
            screen_w - drawer_w - 16.0,
            top_bar.bottom() + 10.0,
            drawer_w,
            drawer_h,
        );

        Self {
            screen_w,
            screen_h,
            cols,
            rows,
            icon_size: eff_icon,
            page_count,
            dock_len,
            top_bar,
            search_pill,
            edit_btn,
            add_btn,
            bg_btn,
            settings_btn,
            close_btn,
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

    /// Bounding rectangle covering `p.span_w × p.span_h` cells in page-local DIPs.
    pub fn placed_rect(&self, p: &PlacedSlot) -> Rect {
        rect(
            self.grid_bounds.x + p.col as f32 * self.cell_w,
            self.grid_bounds.y + p.row as f32 * self.cell_h,
            p.span_w as f32 * self.cell_w,
            p.span_h as f32 * self.cell_h,
        )
    }

    /// Visual frosted card rectangle for an expanded multi-cell folder.
    pub fn card_rect(&self, p: &PlacedSlot) -> Rect {
        self.placed_rect(p).inset(7.0, 7.0)
    }

    /// Header bar rectangle (in card-local or page-local coordinates when passed `card`).
    pub fn card_header_rect(&self, card: Rect, size: FolderSize) -> Rect {
        let h = if size == FolderSize::Strip { 22.0 } else { 30.0 };
        rect(card.x, card.y, card.w, h)
    }

    /// Direct icon tile rect inside an expanded folder card (coordinates match `card`'s frame).
    pub fn card_inner_tile_rect(&self, card: Rect, size: FolderSize, inner_idx: usize) -> Rect {
        let (ic, ir) = size.inner_grid();
        let ic = ic.max(1);
        let ir = ir.max(1);
        let header_h = if size == FolderSize::Strip { 22.0 } else { 30.0 };
        let pad_x = 10.0;
        let pad_b = 8.0;
        let body = rect(
            card.x + pad_x,
            card.y + header_h,
            (card.w - pad_x * 2.0).max(16.0),
            (card.h - header_h - pad_b).max(16.0),
        );
        let cw = body.w / ic as f32;
        let ch = body.h / ir as f32;
        let col = inner_idx % ic;
        let row = inner_idx / ic;
        rect(
            body.x + col as f32 * cw + 2.0,
            body.y + row as f32 * ch + 2.0,
            (cw - 4.0).max(16.0),
            (ch - 4.0).max(16.0),
        )
    }

    /// Crisp icon square size inside a folder card's inner tile.
    pub fn card_inner_icon_size(&self, card: Rect, size: FolderSize) -> f32 {
        let tile = self.card_inner_tile_rect(card, size, 0);
        let label_reserve = if tile.h < 56.0 { 12.0 } else { 18.0 };
        tile.w
            .min(tile.h - label_reserve)
            .mul_add(0.86, 0.0)
            .clamp(22.0, 58.0)
    }

    /// Cell rectangle for 1×1 slot `index` inside page 0's local coordinates.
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

    /// Visual tile rect (icon + label) centered inside a 1×1 grid cell.
    pub fn tile_rect(&self, index: usize) -> Rect {
        let cell = self.slot_rect(index);
        self.tile_rect_in(cell)
    }

    /// Visual tile rect (icon + label) centered inside an arbitrary 1×1 cell rect.
    pub fn tile_rect_in(&self, cell: Rect) -> Rect {
        let w = (self.icon_size + 40.0).min(cell.w - 4.0);
        let h = (self.icon_size + 32.0).min(cell.h - 2.0);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    /// Icon squircle rect inside a 1×1 grid cell.
    pub fn slot_icon_rect(&self, index: usize) -> Rect {
        let tile = self.tile_rect(index);
        rect(
            tile.cx() - self.icon_size * 0.5,
            tile.y + 6.0,
            self.icon_size,
            self.icon_size,
        )
    }

    pub fn slot_icon_rect_in(&self, cell: Rect) -> Rect {
        let tile = self.tile_rect_in(cell);
        rect(
            tile.cx() - self.icon_size * 0.5,
            tile.y + 6.0,
            self.icon_size,
            self.icon_size,
        )
    }

    pub fn cell_at(&self, cursor: (f32, f32)) -> (usize, usize) {
        let col = ((cursor.0 - self.grid_bounds.x) / self.cell_w)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as usize;
        let row = ((cursor.1 - self.grid_bounds.y) / self.cell_h)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as usize;
        (col, row)
    }

    /// Rectangle of page dot `page`.
    pub fn dot_rect(&self, page: usize) -> Rect {
        let pitch = 16.0;
        let total = self.page_count as f32 * pitch;
        let start_x = self.dots_pill.cx() - total * 0.5;
        rect(start_x + page as f32 * pitch, self.dots_pill.y, pitch, self.dots_pill.h)
    }

    /// Icon rect for dock item `index`.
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
        let cell_w = self.icon_size + 48.0;
        let cell_h = self.icon_size + 42.0;
        let pad_x = 30.0;
        let top_header = 74.0;
        let pad_bottom = 24.0;
        let w = (fcols as f32 * cell_w + pad_x * 2.0).min(self.screen_w - 48.0);
        let h = (top_header + frows as f32 * cell_h + pad_bottom).min(self.screen_h - 80.0);
        rect((self.screen_w - w) * 0.5, (self.screen_h - h) * 0.46, w, h)
    }

    pub fn folder_cols(&self, item_count: usize) -> usize {
        if item_count <= 9 {
            3
        } else if item_count <= 16 {
            4
        } else {
            5
        }
    }

    pub fn folder_title_rect(&self, modal: Rect) -> Rect {
        rect(modal.x + 28.0, modal.y + 18.0, modal.w - 56.0, 42.0)
    }

    pub fn folder_item_rect(&self, modal: Rect, index: usize, item_count: usize) -> Rect {
        let fcols = self.folder_cols(item_count);
        let frows = item_count.max(1).div_ceil(fcols).clamp(2, 4);
        let area = rect(modal.x + 28.0, modal.y + 74.0, modal.w - 56.0, modal.h - 98.0);
        let cw = area.w / fcols as f32;
        let ch = area.h / frows as f32;
        let col = index % fcols;
        let row = index / fcols;
        let w = (self.icon_size + 38.0).min(cw - 4.0);
        let h = (self.icon_size + 32.0).min(ch - 2.0);
        let cell = rect(area.x + col as f32 * cw, area.y + row as f32 * ch, cw, ch);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    /// Computes tile rect inside the search results grid.
    pub fn search_tile_rect(&self, index: usize) -> Rect {
        let cols = (self.search_grid_bounds.w / (self.icon_size + 52.0)).floor() as usize;
        let cols = cols.clamp(4, 9);
        let cw = self.search_grid_bounds.w / cols as f32;
        let ch = self.icon_size + 46.0;
        let col = index % cols;
        let row = index / cols;
        let cell = rect(
            self.search_grid_bounds.x + col as f32 * cw,
            self.search_grid_bounds.y + row as f32 * ch,
            cw,
            ch,
        );
        let w = (self.icon_size + 40.0).min(cw - 4.0);
        let h = (self.icon_size + 34.0).min(ch - 2.0);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    pub fn edge_flip_dir(&self, x: f32) -> Option<i32> {
        if x <= 44.0 {
            Some(-1)
        } else if x >= self.screen_w - 44.0 {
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
    dragging_from: Option<ItemLocation>,
    open_folder: Option<(usize, usize)>,
    current_page: usize,
    cursor: (f32, f32),
) -> DragIntent {
    let (cx, cy) = cursor;

    // Open folder modal takes top priority.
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

    // Edge flip check (above dock)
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

    let source_folder = match dragging_from {
        Some(ItemLocation::FolderItem { page, folder, .. }) => Some((page, folder)),
        _ => None,
    };

    if let Some(page) = board.pages.get(current_page) {
        let placed = pack_page_slots(&page.slots, layout.cols, layout.rows);
        if !dragging_is_folder {
            for p in &placed {
                let slot = &page.slots[p.slot_idx];
                match slot {
                    Slot::Folder(folder) if folder.size.is_expanded() => {
                        let card = layout.card_rect(p);
                        if card.contains(cx, cy) {
                            if source_folder == Some((current_page, p.slot_idx)) {
                                // Reorder within the same expanded card.
                                let cap = folder.size.direct_capacity().max(1);
                                let shown = folder.items.len().min(cap);
                                let mut best = shown.saturating_sub(1);
                                let mut best_d = f32::MAX;
                                for i in 0..shown.max(1) {
                                    let r = layout.card_inner_tile_rect(card, folder.size, i);
                                    let d = (cx - r.cx()).hypot(cy - r.cy());
                                    if d < best_d {
                                        best_d = d;
                                        best = i;
                                    }
                                }
                                return DragIntent::ReorderInFolder { index: best };
                            }
                            return DragIntent::InsertIntoFolder {
                                page: current_page,
                                slot: p.slot_idx,
                            };
                        }
                    }
                    Slot::Folder(_) => {
                        let icon = layout.slot_icon_rect_in(layout.placed_rect(p));
                        if (cx - icon.cx()).hypot(cy - icon.cy()) <= layout.icon_size * 0.62 {
                            return DragIntent::InsertIntoFolder {
                                page: current_page,
                                slot: p.slot_idx,
                            };
                        }
                    }
                    Slot::App(_) => {
                        let icon = layout.slot_icon_rect_in(layout.placed_rect(p));
                        if (cx - icon.cx()).hypot(cy - icon.cy()) <= layout.icon_size * 0.52 {
                            return DragIntent::MergeIntoSlot {
                                page: current_page,
                                slot: p.slot_idx,
                            };
                        }
                    }
                }
            }
        }
    }

    let index = nearest_page_insert_index(layout, board, current_page, cursor);
    if source_folder.is_some() {
        return DragIntent::ExtractFromFolder {
            page: current_page,
            index,
        };
    }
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
    let Some(page) = board.pages.get(page_idx) else {
        return 0;
    };
    if page.slots.is_empty() {
        return 0;
    }
    let placed = pack_page_slots(&page.slots, layout.cols, layout.rows);
    let mut best = page.slots.len();
    let mut best_d = f32::MAX;
    for p in &placed {
        let r = layout.placed_rect(p);
        let d = (cursor.0 - r.cx()).hypot(cursor.1 - r.cy());
        if d < best_d {
            best_d = d;
            best = p.slot_idx;
        }
    }
    // If cursor is well to the right/bottom of the last item, append at end.
    if let Some(last) = placed.last() {
        let lr = layout.placed_rect(last);
        if cursor.1 > lr.bottom() + 4.0 || (cursor.1 >= lr.y && cursor.0 > lr.right() + 4.0) {
            return page.slots.len();
        }
    }
    best.min(page.slots.len())
}
