use crate::model::{Board, FolderSize, ItemLocation, Slot};
use smooth_shapes::{rect, Rect};

/// Role-based typography scale derived from Windows 11's Accessibility "Text size"
/// (`TextScaleFactor`, `1.0..=2.25`). All sizes are in DIPs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Typography {
    pub text_scale: f32,
    pub tile_label_size: f32,
    pub tile_label_line_h: f32,
    pub card_label_size: f32,
    pub card_label_line_h: f32,
    pub card_title_size: f32,
    pub card_strip_title_size: f32,
    pub card_badge_size: f32,
    pub bar_text_size: f32,
    pub bar_btn_text_size: f32,
    pub sub_label_size: f32,
    pub modal_title_size: f32,
    pub drawer_title_size: f32,
    pub drawer_section_size: f32,
    pub drawer_row_title_size: f32,
    pub drawer_row_sub_size: f32,
    pub drawer_btn_size: f32,
    pub drawer_input_size: f32,
    pub menu_text_size: f32,
    pub taskbar_clock_size: f32,
    pub taskbar_date_size: f32,
    pub taskbar_tooltip_size: f32,
}

fn scale_t(base: f32, ts: f32, slope: f32, max: f32) -> f32 {
    (base * (1.0 + (ts - 1.0) * slope)).clamp(base, max)
}

impl Typography {
    pub fn from_text_scale(text_scale: f32) -> Self {
        let ts = text_scale.clamp(1.0, 2.25);
        let tile_label_size = scale_t(12.5, ts, 0.78, 21.0);
        let card_label_size = scale_t(11.5, ts, 0.68, 17.5);
        Self {
            text_scale: ts,
            tile_label_size,
            tile_label_line_h: (tile_label_size * 1.24).ceil(),
            card_label_size,
            card_label_line_h: (card_label_size * 1.24).ceil(),
            card_title_size: scale_t(13.0, ts, 0.65, 20.0),
            card_strip_title_size: scale_t(12.0, ts, 0.65, 18.0),
            card_badge_size: scale_t(11.0, ts, 0.55, 16.0),
            bar_text_size: scale_t(13.5, ts, 0.55, 20.0),
            bar_btn_text_size: scale_t(13.0, ts, 0.55, 19.0),
            sub_label_size: scale_t(10.5, ts, 0.65, 16.5),
            modal_title_size: scale_t(20.0, ts, 0.50, 30.0),
            drawer_title_size: scale_t(18.0, ts, 0.60, 28.0),
            drawer_section_size: scale_t(12.0, ts, 0.80, 21.0),
            drawer_row_title_size: scale_t(13.0, ts, 0.85, 23.0),
            drawer_row_sub_size: scale_t(11.5, ts, 0.80, 20.0),
            drawer_btn_size: scale_t(12.5, ts, 0.75, 21.0),
            drawer_input_size: scale_t(14.0, ts, 0.80, 24.0),
            menu_text_size: scale_t(13.0, ts, 0.80, 22.5),
            taskbar_clock_size: scale_t(13.0, ts, 0.60, 20.0),
            taskbar_date_size: scale_t(11.0, ts, 0.60, 17.0),
            taskbar_tooltip_size: scale_t(12.5, ts, 0.75, 21.0),
        }
    }
}

impl Default for Typography {
    fn default() -> Self {
        Self::from_text_scale(1.0)
    }
}

/// Dynamic row & spacing metrics for scrollable side drawers and context menus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawerMetrics {
    pub pad: f32,
    pub body_top: f32,
    pub section_h: f32,
    pub option_row_h: f32,
    pub option_title_h: f32,
    pub option_sub_h: f32,
    pub btn_h: f32,
    pub chip_h: f32,
    pub input_h: f32,
    pub catalog_row_h: f32,
    pub wrap_grid_presets: bool,
    pub menu_row_h: f32,
}

/// Parameters controlling how the Desktop/Overlay layout adapts to taskbar mode, text scale, and chrome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenLayoutOptions {
    pub cols: usize,
    pub rows: usize,
    pub icon_size: f32,
    pub dock_len: usize,
    pub page_count: usize,
    pub text_scale: f32,
    pub bottom_inset: f32,
    pub show_dock: bool,
    pub show_close_btn: bool,
}

impl Default for ScreenLayoutOptions {
    fn default() -> Self {
        Self {
            cols: 8,
            rows: 4,
            icon_size: 56.0,
            dock_len: 0,
            page_count: 1,
            text_scale: 1.0,
            bottom_inset: 0.0,
            show_dock: true,
            show_close_btn: true,
        }
    }
}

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

/// A bounded view into a logical list. Rendering, hit testing and keyboard
/// navigation use the same absolute range, including a short last page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemPage {
    pub index: usize,
    pub count: usize,
    pub capacity: usize,
    pub items: std::ops::Range<usize>,
}

impl ItemPage {
    pub(crate) fn new(len: usize, capacity: usize, requested: usize) -> Self {
        let count = len.div_ceil(capacity).max(1);
        let index = requested.min(count - 1);
        let start = index * capacity;
        Self {
            index,
            count,
            capacity,
            items: start..start.saturating_add(capacity).min(len),
        }
    }

    pub fn step(&self, delta: isize) -> usize {
        self.index.saturating_add_signed(delta).min(self.count - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMove {
    Left,
    Right,
    Up,
    Down,
    Page(isize),
    First,
    Last,
}

pub use ListMove as SearchMove;

/// A context menu keeps its outer bounds and controls stationary when the
/// last page is shorter. Only visible, occupied rows are interactive.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextList {
    pub area: Rect,
    pub page: ItemPage,
    pub footer: Option<Rect>,
    pub selected: usize,
    row_h: f32,
    len: usize,
}

impl ContextList {
    pub fn row(&self, index: usize) -> Option<Rect> {
        if !self.page.items.contains(&index) {
            return None;
        }
        let offset = index - self.page.items.start;
        Some(rect(
            self.area.x + 6.,
            self.area.y + 6. + offset as f32 * self.row_h,
            self.area.w - 12.,
            self.row_h,
        ))
    }

    pub fn navigate(&self, movement: ListMove) -> Option<usize> {
        let last = self.len.checked_sub(1)?;
        let step = |delta| {
            let page = self.page.step(delta);
            let offset = self.selected - self.page.items.start;
            (page * self.page.capacity).saturating_add(offset).min(last)
        };
        Some(match movement {
            ListMove::First => 0,
            ListMove::Last => last,
            ListMove::Up => self.selected.saturating_sub(1),
            ListMove::Down => self.selected.saturating_add(1).min(last),
            ListMove::Left => step(-1),
            ListMove::Right => step(1),
            ListMove::Page(delta) => step(delta),
        })
    }
}

/// Coordinates local to the Add & Organize drawer. The first two logical
/// rows are tool pairs, so even a two-row viewport can page to every app.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogPage {
    pub page: ItemPage,
    pub footer: Rect,
    first_row: Rect,
}

impl CatalogPage {
    fn row(&self, index: usize) -> Option<Rect> {
        if !self.page.items.contains(&index) {
            return None;
        }
        let offset = index - self.page.items.start;
        Some(
            self.first_row
                .offset(0., offset as f32 * (self.first_row.h + 4.)),
        )
    }

    pub fn tools(&self) -> Option<[Rect; 4]> {
        let top = self.row(0)?;
        let bottom = self.row(1)?;
        let width = (top.w - 8.) * 0.5;
        let left = |row: Rect| rect(row.x, row.y, width, row.h);
        let right = |row: Rect| left(row).offset(width + 8., 0.);
        Some([left(top), right(top), left(bottom), right(bottom)])
    }

    pub fn apps(&self) -> std::ops::Range<usize> {
        self.page.items.start.saturating_sub(2)..self.page.items.end.saturating_sub(2)
    }

    pub fn app_row(&self, index: usize) -> Option<Rect> {
        self.row(index.checked_add(2)?)
    }
}

struct SearchGrid {
    cols: usize,
    capacity: usize,
    tile_w: f32,
    tile_h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenLayout {
    pub spacing_percent: u16,
    pub screen_w: f32,
    pub screen_h: f32,
    pub cols: usize,
    pub rows: usize,
    pub icon_size: f32,
    pub page_count: usize,
    pub dock_len: usize,

    pub typo: Typography,
    pub tile_max_lines: u8,
    pub tile_label_h: f32,
    pub card_label_h: f32,
    pub show_dock: bool,
    pub bottom_inset: f32,
    pub show_close_btn: bool,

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

/// Minimum logical canvas shared by the desktop and floating taskbar.
pub const MIN_VIEW_WIDTH: f32 = 640.;
pub const MIN_VIEW_HEIGHT: f32 = 460.;

const MAX_DOTS: usize = 21;
const DOT_PITCH: f32 = 16.0;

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
        Self::compute_with_options(
            screen_w,
            screen_h,
            ScreenLayoutOptions {
                cols,
                rows,
                icon_size,
                dock_len,
                page_count,
                text_scale: 1.0,
                bottom_inset: 0.0,
                show_dock: true,
                show_close_btn: true,
            },
        )
    }

    pub fn compute_with_options(screen_w: f32, screen_h: f32, opts: ScreenLayoutOptions) -> Self {
        Self::compute_with_spacing(screen_w, screen_h, opts, 100)
    }

    pub fn compute_with_spacing(
        screen_w: f32,
        screen_h: f32,
        opts: ScreenLayoutOptions,
        spacing_percent: u16,
    ) -> Self {
        let spacing_percent = spacing_percent.clamp(80, 125);
        let spacing = f32::from(spacing_percent) / 100.;

        let cols = opts.cols.clamp(4, 12);
        let rows = opts.rows.clamp(3, 8);
        let page_count = opts.page_count.max(1);
        let screen_w = screen_w.max(MIN_VIEW_WIDTH);
        let screen_h = screen_h.max(MIN_VIEW_HEIGHT);
        let typo = Typography::from_text_scale(opts.text_scale);
        // In trial mode the two bars can together occupy more than a
        // quarter of a short display. Bound only the minimum usable canvas.
        let minimum_content = if opts.show_dock { 345. } else { 315. };
        let bottom_inset = opts.bottom_inset.clamp(0., screen_h - minimum_content);

        let side_pad = (screen_w * 0.036).clamp(16.0, 56.0);
        let top_y = (screen_h * 0.024).clamp(12.0, 26.0);
        let base_bar_h = if screen_h < 600.0 { 38.0 } else { 42.0 };
        let bar_h = (base_bar_h + (typo.bar_text_size - 13.5).max(0.0) * 1.4)
            .round()
            .clamp(38.0, 56.0);
        let top_bar = rect(side_pad, top_y, screen_w - side_pad * 2.0, bar_h);

        let btn_gap = 8.0 * spacing;
        let icon_btn_w = bar_h;
        let btn_scale = (typo.bar_btn_text_size / 13.0).clamp(1.0, 1.55);
        let add_w = ((if screen_w < 980.0 { 68.0 } else { 78.0 }) * btn_scale)
            .round()
            .clamp(68.0, 114.0);
        let edit_w = ((if screen_w < 980.0 { 66.0 } else { 76.0 }) * btn_scale)
            .round()
            .clamp(66.0, 112.0);

        let right = screen_w - side_pad;
        let (close_btn, settings_right) = if opts.show_close_btn {
            let cb = rect(right - icon_btn_w, top_y, icon_btn_w, bar_h);
            (cb, cb.x - btn_gap)
        } else {
            (Rect::default(), right)
        };
        let settings_btn = rect(settings_right - icon_btn_w, top_y, icon_btn_w, bar_h);
        let bg_btn = rect(
            settings_btn.x - btn_gap - icon_btn_w,
            top_y,
            icon_btn_w,
            bar_h,
        );
        let add_btn = rect(bg_btn.x - btn_gap - add_w, top_y, add_w, bar_h);
        let edit_btn = rect(add_btn.x - btn_gap - edit_w, top_y, edit_w, bar_h);

        let max_search_w = (edit_btn.x - side_pad - 16.0).max(150.0);
        let search_w = (screen_w * 0.28).clamp(200.0, 420.0).min(max_search_w);
        let search_x = ((screen_w - search_w) * 0.5)
            .min(edit_btn.x - 14.0 - search_w)
            .max(side_pad);
        let search_pill = rect(search_x, top_y, search_w, bar_h);

        let bottom_floor = (screen_h - bottom_inset).max(top_bar.bottom() + 200.0);
        let compact_h = bottom_floor < 620.0;

        // Dock at bottom (hidden when the floating Glass Taskbar is active).
        let (dock_pill, dock_icon_size, dock_step) = if opts.show_dock {
            let dock_icon_size =
                (opts.icon_size * if compact_h { 0.80 } else { 0.90 }).clamp(38.0, 62.0);
            let dock_pad_x = if compact_h { 14.0 } else { 18.0 };
            let dock_pad_y = if compact_h { 8.0 } else { 11.0 };
            let dock_gap = if compact_h { 10.0 } else { 14.0 } * spacing;
            let shown_dock = opts.dock_len.max(1) as f32;
            let natural_w = shown_dock * dock_icon_size + (shown_dock - 1.) * dock_gap;
            let usable_w = screen_w - 2. * (side_pad + dock_pad_x);
            // Scale the gaps and icons together so the first and last pin
            // always retain symmetric hit areas inside the glass.
            let fit = (usable_w / natural_w).min(1.);
            let dock_icon_size = dock_icon_size * fit;
            let dock_step = dock_icon_size + dock_gap * fit;
            let dock_w = natural_w * fit + dock_pad_x * 2.;
            let dock_h = dock_icon_size + dock_pad_y * 2.0;
            let dock_bottom_margin = if bottom_inset > 0.0 {
                8.0
            } else {
                (screen_h * 0.020).clamp(10.0, 24.0)
            };
            let dp = rect(
                (screen_w - dock_w) * 0.5,
                bottom_floor - dock_bottom_margin - dock_h,
                dock_w,
                dock_h,
            );
            (dp, dock_icon_size, dock_step)
        } else {
            let dock_icon_size = (opts.icon_size * 0.80).clamp(32.0, 56.0);
            let dock_step = dock_icon_size + 10.0;
            let dp = rect(screen_w * 0.5, bottom_floor, 0.0, 0.0);
            (dp, dock_icon_size, dock_step)
        };

        // Dots capsule cleanly above dock (or above taskbar horizon when dock is hidden).
        let dots_w = (page_count.min(MAX_DOTS) as f32 * DOT_PITCH + 24.0).max(52.0);
        let dots_h = if compact_h { 20.0 } else { 24.0 };
        let dots_gap = if compact_h { 8.0 } else { 12.0 } * spacing;
        let dots_pill = rect(
            (screen_w - dots_w) * 0.5,
            dock_pill.y - dots_gap - dots_h,
            dots_w,
            dots_h,
        );

        // Grid bounds strictly bounded between top bar and dots capsule (or bottom_floor on single-page taskbar mode).
        let grid_top = top_bar.bottom() + (screen_h * 0.020).clamp(10.0, 24.0);
        let grid_bottom = if !opts.show_dock && page_count <= 1 {
            bottom_floor - (screen_h * 0.014).clamp(8.0, 16.0)
        } else {
            dots_pill.y - (screen_h * 0.014).clamp(8.0, 18.0)
        };
        let avail_w = screen_w - side_pad * 2.0;
        let avail_h = (grid_bottom - grid_top).max(1.0);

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

        // Choose 2-line or 1-line desktop labels so icons and labels never clip at 100%..=225% text scale.
        let two_line_h = typo.tile_label_line_h * 2.0 + 4.0;
        let one_line_h = typo.tile_label_line_h + 4.0;
        let tile_max_lines: u8 = if cell_h >= 40.0 + two_line_h + 16.0 {
            2
        } else {
            1
        };
        let tile_label_h = if tile_max_lines == 2 {
            two_line_h
        } else {
            one_line_h
        };
        let card_label_h = typo.card_label_line_h + 4.0;

        let eff_icon = opts
            .icon_size
            .min((cell_w - 24.0).max(32.0))
            .min((cell_h - tile_label_h - 14.0).max(32.0))
            .clamp(32.0, 88.0);

        let search_w_grid = (screen_w * 0.72).clamp(480.0, 1020.0).min(screen_w - 40.0);
        let search_bottom = dock_pill.y - 16.0;
        let search_grid_bounds = rect(
            (screen_w - search_w_grid) * 0.5,
            top_bar.bottom() + 18.0,
            search_w_grid,
            (search_bottom - (top_bar.bottom() + 18.0)).max(140.0),
        );

        let drawer_w = (388.0 * (1.0 + (typo.text_scale - 1.0) * 0.45))
            .round()
            .clamp(388.0, 560.0)
            .min(screen_w - 28.0);
        let drawer_top = top_bar.bottom() + 10.0;
        let drawer_h = (bottom_floor - drawer_top - 12.0).max(240.0);
        let drawer_rect = rect(screen_w - drawer_w - 16.0, drawer_top, drawer_w, drawer_h);

        Self {
            screen_w,
            screen_h,
            cols,
            rows,
            icon_size: eff_icon,
            page_count,
            dock_len: opts.dock_len,
            spacing_percent,
            typo,
            tile_max_lines,
            tile_label_h,
            card_label_h,
            show_dock: opts.show_dock,
            bottom_inset,
            show_close_btn: opts.show_close_btn,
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

    /// Dynamic row/padding metrics for side drawers and context menus adapted to `text_scale`.
    pub fn drawer_metrics(&self) -> DrawerMetrics {
        let t = &self.typo;
        let option_title_h = (t.drawer_row_title_size * 1.38).ceil();
        let option_sub_h = (t.drawer_row_sub_size * 1.35).ceil();
        DrawerMetrics {
            pad: 18.0,
            body_top: (t.drawer_title_size * 1.55 + 28.0).ceil().clamp(56.0, 76.0),
            section_h: (t.drawer_section_size * 1.45 + 4.0)
                .ceil()
                .clamp(22.0, 36.0),
            option_row_h: (option_title_h + option_sub_h + 12.0)
                .ceil()
                .clamp(44.0, 74.0),
            option_title_h,
            option_sub_h,
            btn_h: (t.drawer_btn_size * 1.65 + 12.0).ceil().clamp(34.0, 50.0),
            chip_h: (t.drawer_btn_size * 1.55 + 10.0).ceil().clamp(30.0, 46.0),
            input_h: (t.drawer_input_size * 1.65 + 16.0).ceil().clamp(40.0, 58.0),
            catalog_row_h: (t.drawer_row_title_size * 1.7 + 20.0)
                .ceil()
                .clamp(42.0, 62.0),
            wrap_grid_presets: t.text_scale >= 1.6,
            menu_row_h: (t.menu_text_size * 1.65 + 10.0).ceil().clamp(32.0, 54.0),
        }
    }

    pub fn catalog_page(&self, len: usize, requested: usize) -> CatalogPage {
        let metrics = self.drawer_metrics();
        let area = self.drawer_rect;
        let width = area.w - 2. * metrics.pad;
        let footer_h = metrics.btn_h.clamp(32., 40.);
        let footer = rect(metrics.pad, area.h - 14. - footer_h, width, footer_h);
        let available = footer.y - metrics.body_top - 6.;
        let row_h = metrics.catalog_row_h.min(((available - 4.) * 0.5).floor());
        let capacity = (((available + 4.) / (row_h + 4.)).floor() as usize).max(2);
        CatalogPage {
            page: ItemPage::new(len.saturating_add(2), capacity, requested),
            footer,
            first_row: rect(metrics.pad, metrics.body_top, width, row_h),
        }
    }

    pub fn context_menu(
        &self,
        origin: (f32, f32),
        label_width: f32,
        len: usize,
        selected: usize,
    ) -> ContextList {
        let row_h = self.drawer_metrics().menu_row_h;
        let bottom = self.screen_h - self.bottom_inset;
        let available = bottom - 24. - 12.;
        let footer_h = row_h.min(42.);
        let paged = len as f32 * row_h > available;
        let controls = if paged { footer_h } else { 0. };
        let capacity = (((available - controls) / row_h).floor() as usize).max(1);
        let selected = selected.min(len.saturating_sub(1));
        let page = ItemPage::new(len, capacity, selected / capacity);
        let width = (label_width + 42.).ceil().clamp(224., self.screen_w - 24.);
        let height = 12. + capacity.min(len) as f32 * row_h + controls;
        let x = origin.0.clamp(12., (self.screen_w - width - 12.).max(12.));
        let y = origin.1.clamp(12., (bottom - height - 12.).max(12.));
        let area = rect(x, y, width, height);
        let footer =
            paged.then(|| rect(x + 6., area.bottom() - footer_h - 6., width - 12., footer_h));
        ContextList {
            area,
            page,
            selected,
            row_h,
            footer,
            len,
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

    /// Header bar height adapted to `text_scale` for an expanded folder card.
    pub fn card_header_height(&self, size: FolderSize) -> f32 {
        if size == FolderSize::Strip {
            (self.typo.card_strip_title_size * 1.45 + 6.0)
                .ceil()
                .clamp(24.0, 38.0)
        } else {
            (self.typo.card_title_size * 1.55 + 10.0)
                .ceil()
                .clamp(32.0, 48.0)
        }
    }

    /// Header bar rectangle (in card-local or page-local coordinates when passed `card`).
    pub fn card_header_rect(&self, card: Rect, size: FolderSize) -> Rect {
        rect(card.x, card.y, card.w, self.card_header_height(size))
    }

    /// Direct icon tile rect inside an expanded folder card (coordinates match `card`'s frame).
    pub fn card_inner_tile_rect(&self, card: Rect, size: FolderSize, inner_idx: usize) -> Rect {
        let (ic, ir) = size.inner_grid();
        let ic = ic.max(1);
        let ir = ir.max(1);
        let header_h = self.card_header_height(size);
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

    /// Whether an inner folder-card tile has enough vertical room to display a crisp 1-line label.
    pub fn card_inner_show_label(&self, tile: Rect) -> bool {
        tile.h >= 26.0 + 3.0 + self.typo.card_label_line_h + 7.0
    }

    /// Crisp icon square size inside a folder card's inner tile.
    pub fn card_inner_icon_size(&self, card: Rect, size: FolderSize) -> f32 {
        let tile = self.card_inner_tile_rect(card, size, 0);
        let label_reserve = if self.card_inner_show_label(tile) {
            self.typo.card_label_line_h + 7.0
        } else {
            4.0
        };
        tile.w
            .min((tile.h - label_reserve).max(20.0))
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
        let w = (self.icon_size + 56.0 * self.typo.text_scale.sqrt())
            .max(118.0)
            .min((cell.w - 6.0).max(32.0));
        let h = (self.icon_size + self.tile_label_h + 14.0).min((cell.h - 2.0).max(32.0));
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

    /// Absolute page indices and bounds share a sliding window, keeping
    /// painting and hit testing bounded regardless of the layout's length.
    pub fn visible_dots(
        &self,
        current: usize,
    ) -> impl ExactSizeIterator<Item = (usize, Rect)> + '_ {
        let count = self.page_count.min(MAX_DOTS);
        let start = current
            .saturating_sub(count / 2)
            .min(self.page_count - count);
        (0..count).map(move |offset| (start + offset, self.dot_rect(offset)))
    }

    /// Local position in the row of visible dots.
    pub fn dot_rect(&self, offset: usize) -> Rect {
        let total = self.page_count.min(MAX_DOTS) as f32 * DOT_PITCH;
        let start_x = self.dots_pill.cx() - total * 0.5;
        rect(
            start_x + offset as f32 * DOT_PITCH,
            self.dots_pill.y,
            DOT_PITCH,
            self.dots_pill.h,
        )
    }

    pub fn dock_hit_rect(&self, index: usize) -> Rect {
        let pad = ((self.dock_step - self.dock_icon_size) * 0.48).min(4.);
        self.dock_slot_rect(index).inset(-pad, -4.)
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

    fn folder_header_height(&self) -> f32 {
        (self.typo.modal_title_size * 1.6 + 34.0)
            .ceil()
            .clamp(74.0, 96.0)
    }

    fn folder_available_height(&self) -> f32 {
        self.screen_h - self.bottom_inset - self.top_bar.bottom() - 28.0
    }

    fn folder_cell_height(&self) -> f32 {
        (self.icon_size + self.tile_label_h + 20.0).ceil()
    }

    fn folder_cell_width(&self) -> f32 {
        (self.icon_size + 52.0 * self.typo.text_scale.sqrt()).max(114.0)
    }

    pub fn folder_cols(&self, item_count: usize) -> usize {
        let wanted = match item_count {
            0..=9 => 3,
            10..=16 => 4,
            _ => 5,
        };
        let fit = ((self.screen_w - 108.0) / self.folder_cell_width()).floor() as usize;
        wanted.min(fit.max(1))
    }

    fn folder_rows(&self, item_count: usize) -> usize {
        let wanted = item_count
            .div_ceil(self.folder_cols(item_count))
            .clamp(2, 4);
        let height = self.folder_available_height() - self.folder_header_height() - 24.0;
        let fit = (height / self.folder_cell_height()).floor() as usize;
        wanted.min(fit.max(1))
    }

    pub fn folder_page(&self, item_count: usize, requested: usize) -> ItemPage {
        let capacity = self.folder_cols(item_count) * self.folder_rows(item_count);
        ItemPage::new(item_count, capacity, requested)
    }

    /// Expanded folder modal centered above the taskbar. Keep dimensions
    /// stable when navigating to a partially filled final page.
    pub fn folder_modal_rect(&self, item_count: usize) -> Rect {
        let fcols = self.folder_cols(item_count);
        let frows = self.folder_rows(item_count);
        let usable_top = self.top_bar.bottom() + 12.0;
        let usable_h = self.folder_available_height();
        let w = (fcols as f32 * self.folder_cell_width() + 60.0).min(self.screen_w - 48.0);
        let h = (self.folder_header_height() + frows as f32 * self.folder_cell_height() + 24.0)
            .min(usable_h);
        rect(
            (self.screen_w - w) * 0.5,
            usable_top + (usable_h - h) * 0.48,
            w,
            h,
        )
    }

    pub fn folder_title_rect(&self, modal: Rect) -> Rect {
        let title_h = (self.typo.modal_title_size * 1.45 + 10.0)
            .ceil()
            .clamp(40.0, 56.0);
        rect(modal.x + 28.0, modal.y + 18.0, modal.w - 56.0, title_h)
    }

    /// Convert an absolute index to a position on its own page. Callers
    /// should enumerate only the range returned by folder_page.
    pub fn folder_item_rect(&self, modal: Rect, index: usize, item_count: usize) -> Rect {
        let fcols = self.folder_cols(item_count);
        let frows = self.folder_rows(item_count);
        let index = index % (fcols * frows);
        let top_header = self.folder_header_height();
        let area = rect(
            modal.x + 28.0,
            modal.y + top_header,
            modal.w - 56.0,
            (modal.h - top_header - 24.0).max(60.0),
        );
        let cw = area.w / fcols as f32;
        let ch = area.h / frows as f32;
        let col = index % fcols;
        let row = index / fcols;
        let w = (self.icon_size + 48.0 * self.typo.text_scale.sqrt())
            .max(110.0)
            .min((cw - 4.0).max(32.0));
        let h = (self.icon_size + self.tile_label_h + 14.0).min((ch - 2.0).max(32.0));
        let cell = rect(area.x + col as f32 * cw, area.y + row as f32 * ch, cw, ch);
        rect(cell.cx() - w * 0.5, cell.cy() - h * 0.5, w, h)
    }

    pub fn search_footer_rect(&self) -> Rect {
        let area = self.search_grid_bounds;
        rect(area.x, area.bottom() - 40., area.w, 40.)
    }

    fn search_grid(&self) -> SearchGrid {
        let sub_h = (self.typo.sub_label_size * 1.35 + 2.0).ceil();
        let tile_h =
            (6.0 + self.icon_size + 5.0 + self.typo.tile_label_line_h + 3.0 + sub_h + 4.0).ceil();
        let tile_w = (self.icon_size + 54.0 * self.typo.text_scale.sqrt()).max(114.0);
        let cols = (self.search_grid_bounds.w / (tile_w + 10.0))
            .floor()
            .clamp(3.0, 9.0) as usize;
        let usable_h = self.search_footer_rect().y - self.search_grid_bounds.y;
        let rows = (usable_h / (tile_h + 8.)).floor().max(1.) as usize;
        SearchGrid {
            cols,
            capacity: cols * rows,
            tile_w,
            tile_h,
        }
    }

    /// Selection uses the absolute rank, so resizing preserves the active result.
    pub fn search_page(&self, len: usize, selected: usize) -> ItemPage {
        let capacity = self.search_grid().capacity;
        ItemPage::new(len, capacity, selected / capacity)
    }

    pub fn search_move(&self, len: usize, selected: usize, direction: SearchMove) -> Option<usize> {
        let last = len.checked_sub(1)?;
        let i = selected.min(last);
        let cols = self.search_grid().cols;
        Some(match direction {
            SearchMove::First => 0,
            SearchMove::Last => last,
            SearchMove::Left => i.saturating_sub(1),
            SearchMove::Right => (i + 1).min(last),
            SearchMove::Up => i.checked_sub(cols).unwrap_or(i),
            SearchMove::Down if i / cols == last / cols => i,
            SearchMove::Down => i.saturating_add(cols).min(last),
            SearchMove::Page(delta) => {
                let page = self.search_page(len, i);
                (page.step(delta) * page.capacity)
                    .saturating_add(i % page.capacity)
                    .min(last)
            }
        })
    }

    pub fn search_hit(&self, len: usize, selected: usize, x: f32, y: f32) -> Option<usize> {
        self.search_page(len, selected)
            .items
            .find(|i| self.search_tile_rect(*i).contains(x, y))
    }

    /// Absolute result index on its own page, including the folder subtitle.
    pub fn search_tile_rect(&self, index: usize) -> Rect {
        let grid = self.search_grid();
        let index = index % grid.capacity;
        let cw = self.search_grid_bounds.w / grid.cols as f32;
        let col = index % grid.cols;
        let row = index / grid.cols;
        let w = grid.tile_w.min(cw - 6.);
        rect(
            self.search_grid_bounds.x + col as f32 * cw + (cw - w) * 0.5,
            self.search_grid_bounds.y + row as f32 * (grid.tile_h + 8.) + 4.,
            w,
            grid.tile_h,
        )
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
            let source = match dragging_from {
                Some(ItemLocation::FolderItem { page, folder, item })
                    if (page, folder) == (fp, fs) =>
                {
                    item
                }
                _ => 0,
            };
            let capacity = layout.folder_page(count, 0).capacity;
            let visible = layout.folder_page(count, source / capacity);
            let mut best = visible.items.start;
            let mut best_d = f32::MAX;
            for i in visible.items {
                let r = layout.folder_item_rect(modal, i, count);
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

    // Edge flip check (above dock / taskbar zone)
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

    // Dock / Taskbar drop (folders cannot enter the dock/taskbar)
    if !dragging_is_folder {
        if layout.show_dock {
            let dock_zone = layout.dock_pill.inset(-28.0, -18.0);
            if dock_zone.contains(cx, cy) {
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
        } else if layout.bottom_inset > 0.0 && cy >= layout.screen_h - layout.bottom_inset - 14.0 {
            return DragIntent::DropToDock {
                index: board.dock.len(),
            };
        }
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
