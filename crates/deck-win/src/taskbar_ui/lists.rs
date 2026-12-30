//! Window commands and hidden applications share bounded paging and hit testing.
use super::{paint_app_icon, px, snap_dip, Hasher64, OpenMenuState, OpenOverflowState, TaskbarUi};
use crate::icons::IconStore;
use crate::scene::Pager;
use deck_core::layout::Typography;
use deck_core::taskbar::{
    RunIndicator, TaskbarEntry, TaskbarList, TaskbarListKind, TaskbarMenuCmd, TaskbarMenuItem,
};
use smooth_compose::{Align, Bitmap, Painter, TextStyle};
use smooth_motion::Motion;
use smooth_shapes::{color::Palette, rect, Rect};
use std::rc::Rc;
use std::time::Duration;
use windows_numerics::Vector3;

fn pager_step(view: &TaskbarList, pt: (f32, f32)) -> Option<isize> {
    let footer = view.footer?;
    if !footer.contains(pt.0, pt.1) {
        return None;
    }
    let pager = Pager::centered(footer, view.page.count);
    Some(if pager.previous.contains(pt.0, pt.1) {
        -1
    } else if pager.next.contains(pt.0, pt.1) {
        1
    } else {
        0
    })
}

fn paint_pager(p: &mut Painter, view: &TaskbarList, pal: &Palette) {
    if let Some(footer) = view.footer {
        Pager::centered(footer, view.page.count).paint(p, view.area, &view.page, pal);
    }
}

impl OpenMenuState {
    fn hit(&self, pt: (f32, f32)) -> Option<TaskbarMenuCmd> {
        let index = self.view.hit(pt.0, pt.1)?;
        Some(self.items.get(index)?.cmd.clone())
    }
}

impl OpenOverflowState {
    fn hit(&self, pt: (f32, f32)) -> Option<String> {
        let index = self.view.hit(pt.0, pt.1)?;
        self.keys.get(index - self.view.page.items.start).cloned()
    }
}

impl TaskbarUi {
    pub fn popover_step_at(&self, point: (f32, f32)) -> Option<isize> {
        let view = self
            .menu_state
            .as_ref()
            .map(|m| &m.view)
            .or_else(|| self.overflow_state.as_ref().map(|o| &o.view))?;
        pager_step(view, point)
    }

    /// Consume the wheel even on the first or last page. Scrolling an
    /// open list must never also move the desktop behind it.
    pub fn step_popover(
        &mut self,
        delta: isize,
        entries: &[TaskbarEntry],
        icons: &mut IconStore,
        motion: Motion,
    ) -> Option<Vec<(Rect, f32)>> {
        if let Some(menu) = self.menu_state.take() {
            let next = menu.view.page.step(delta);
            if next != menu.view.page.index {
                self.render_menu(
                    menu.anchor,
                    menu.items,
                    motion,
                    next,
                    false,
                    menu.label_width,
                );
            } else {
                self.menu_state = Some(menu);
            }
        } else if let Some(ov) = self.overflow_state.as_ref() {
            let next = ov.view.page.step(delta);
            if next != ov.view.page.index {
                self.render_overflow(entries, icons, motion, false, next);
            }
        } else {
            return None;
        }
        Some(self.current_input_regions())
    }

    /// Opens the floating glass right-click context menu above `anchor_x_dip` and returns updated input regions.
    pub fn open_menu(
        &mut self,
        anchor_x_dip: f32,
        items: Vec<TaskbarMenuItem>,
        motion: Motion,
    ) -> Vec<(Rect, f32)> {
        self.hide_tooltip(motion);
        self.close_overflow(motion);
        if items.is_empty() {
            return self.close_menu(motion);
        }
        // Measure the menu once. Paging needs only the visible rows.
        let font_sz = Typography::from_text_scale(self.text_scale).menu_text_size;
        let max_label_w = items
            .iter()
            .map(|it| {
                self.gfx
                    .shared
                    .measure(&it.label, font_sz, 550, None)
                    .0
                    .ceil()
            })
            .fold(0.0f32, f32::max);
        self.render_menu(anchor_x_dip, items, motion, 0, true, max_label_w);
        self.current_input_regions()
    }

    fn render_menu(
        &mut self,
        anchor_x_dip: f32,
        items: Vec<TaskbarMenuItem>,
        motion: Motion,
        requested: usize,
        animate_open: bool,
        max_label_w: f32,
    ) {
        let k = self.scale;
        let typo = Typography::from_text_scale(self.text_scale);
        let font_sz = typo.menu_text_size;
        let view = TaskbarList::new(
            &self.layout,
            anchor_x_dip,
            items.len(),
            self.text_scale,
            TaskbarListKind::Menu {
                label_width: max_label_w,
            },
            requested,
        );
        let mr = view.area;
        self.menu_glass.jump(mr, 14.0, k);
        if animate_open {
            let _ = self.menu_glass.glass.pop_in(
                (anchor_x_dip * k, self.layout.main_island.y * k),
                motion.popover(),
            );
        }
        let _ = self.menu_hover.hide(Duration::ZERO);
        let mp = px(mr, k);
        let _ = self.menu_layer.visual.SetOffset(Vector3 {
            X: mp.x,
            Y: mp.y,
            Z: 0.0,
        });

        let pal = self.pal_pop;
        let _ = self.menu_layer.paint(mr.w, mr.h, k, |p| {
            paint_pager(p, &view, &pal);
            for i in view.page.items.clone() {
                let item = &items[i];
                let Some(bounds) = view.row(i) else { continue };
                let y = snap_dip(bounds.y - mr.y, k);
                if item.separator_before && i > view.page.items.start {
                    p.fill(rect(12.0, y - 0.5, mr.w - 24.0, 1.0), 0.5, pal.line);
                }
                let row = rect(6.0, y, bounds.w, bounds.h);
                if item.active_mark {
                    p.circle(row.x + 11.0, row.cy(), 3.2, pal.accent);
                }
                let text_x = if item.active_mark {
                    row.x + 21.0
                } else {
                    row.x + 12.0
                };
                let col = if item.destructive { pal.bad } else { pal.text };
                p.text(
                    &item.label,
                    rect(
                        text_x,
                        row.y,
                        (row.right() - text_x - 10.0).max(20.0),
                        row.h,
                    ),
                    TextStyle {
                        size: font_sz,
                        weight: 550,
                        align: Align::Left,
                        color: col,
                        wrap: false,
                    },
                );
            }
        });

        self.menu_state = Some(OpenMenuState {
            view,
            anchor: anchor_x_dip,
            label_width: max_label_w,
            items,
            hovered_idx: None,
        });
    }

    pub fn close_menu(&mut self, motion: Motion) -> Vec<(Rect, f32)> {
        if self.menu_state.take().is_some() {
            let _ = self.menu_hover.hide(Duration::ZERO);
            self.menu_glass.pop_out(
                motion
                    .content_out()
                    .max(crate::appearance::duration(motion, 85)),
            );
        }
        self.current_input_regions()
    }

    pub fn hit_menu(&self, pt_dip: (f32, f32)) -> Option<TaskbarMenuCmd> {
        self.menu_state.as_ref()?.hit(pt_dip)
    }

    /// Toggles the floating glass overflow popover listing hidden running apps (`+N`).
    pub fn toggle_overflow(
        &mut self,
        entries: &[TaskbarEntry],
        icons: &mut IconStore,
        motion: Motion,
    ) -> Vec<(Rect, f32)> {
        if self.overflow_state.is_some() {
            return self.close_overflow(motion);
        }
        self.hide_tooltip(motion);
        self.close_menu(motion);
        self.render_overflow(entries, icons, motion, true, 0);
        self.current_input_regions()
    }

    pub(super) fn render_overflow(
        &mut self,
        entries: &[TaskbarEntry],
        icons: &mut IconStore,
        motion: Motion,
        animate_open: bool,
        requested: usize,
    ) {
        let Some(ov_btn) = self.layout.overflow_btn else {
            self.close_overflow(motion);
            return;
        };
        let Some(hidden) = entries
            .get(self.layout.visible_app_count..)
            .filter(|s| !s.is_empty())
        else {
            self.close_overflow(motion);
            return;
        };
        let k = self.scale;
        let font_sz = Typography::from_text_scale(self.text_scale).menu_text_size;
        let view = TaskbarList::new(
            &self.layout,
            ov_btn.cx(),
            hidden.len(),
            self.text_scale,
            TaskbarListKind::Overflow,
            requested,
        );
        let visible = &hidden[view.page.items.clone()];
        let ov_r = view.area;
        if animate_open {
            self.overflow_glass.jump(ov_r, 14.0, k);
            let _ = self.overflow_glass.glass.pop_in(
                (ov_btn.cx() * k, self.layout.main_island.y * k),
                motion.popover(),
            );
            let _ = self.overflow_hover.hide(Duration::ZERO);
        } else {
            self.overflow_glass.place(ov_r, 14.0, k, motion.follow());
        }
        let op = px(ov_r, k);
        let _ = self.overflow_layer.visual.SetOffset(Vector3 {
            X: op.x,
            Y: op.y,
            Z: 0.0,
        });

        let pal = self.pal_pop;
        let mut keys = Vec::with_capacity(visible.len());
        let mut oh = Hasher64::new();
        oh.mix_u64(view.page.index as u64);
        oh.mix_u64(view.page.count as u64);
        oh.mix_f32(ov_r.w);
        oh.mix_f32(ov_r.h);
        oh.mix_f32(k);
        oh.mix_f32(font_sz);
        oh.mix_bool(pal.dark);
        oh.mix_color(pal.text);
        oh.mix_color(pal.accent);
        for e in visible {
            keys.push(e.key.clone());
            oh.mix_str(&e.key);
            oh.mix_str(&e.tooltip_title());
            oh.mix_u64(e.indicator() as u64);
            oh.mix_u64(icons.icon_version_for_target(
                &e.target,
                e.icon_path.as_deref(),
                e.primary_hwnd(),
            ));
        }
        let osig = oh.finish();

        let prev_sig = self
            .overflow_state
            .as_ref()
            .map(|s| s.paint_sig)
            .unwrap_or(0);
        let prev_hover = self
            .overflow_state
            .as_ref()
            .filter(|old| old.view == view && old.keys == keys)
            .and_then(|old| old.hovered_idx);
        if prev_hover.is_none() {
            let _ = self.overflow_hover.hide(Duration::ZERO);
        }

        if animate_open || prev_sig != osig || self.overflow_layer.stale() {
            let row_data: Vec<(String, String, Option<Rc<Bitmap>>, RunIndicator)> = visible
                .iter()
                .map(|e| {
                    let bmp =
                        icons.get_for_target(&e.target, e.icon_path.as_deref(), e.primary_hwnd());
                    (e.tooltip_title(), e.name.clone(), bmp, e.indicator())
                })
                .collect();

            let _ = self.overflow_layer.paint(ov_r.w, ov_r.h, k, |p| {
                paint_pager(p, &view, &pal);
                for (i, (title, name, bmp, ind)) in view.page.items.clone().zip(&row_data) {
                    let Some(row) = view.row(i) else { continue };
                    let ry = snap_dip(row.y - ov_r.y, k);
                    let row_h = row.h;
                    let icon_sz = 22.0;
                    let ir = rect(
                        12.0,
                        snap_dip(ry + (row_h - icon_sz) * 0.5, k),
                        icon_sz,
                        icon_sz,
                    );
                    paint_app_icon(p, bmp.as_deref(), name, ir);
                    p.text(
                        title,
                        rect(42.0, ry, (ov_r.w - 64.0).max(24.0), row_h),
                        TextStyle {
                            size: font_sz,
                            weight: 550,
                            align: Align::Left,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    let dot_col = match ind {
                        RunIndicator::Active => Some(pal.accent),
                        RunIndicator::Flashing => Some(pal.warn),
                        RunIndicator::Running | RunIndicator::RunningMulti => Some(pal.dim),
                        RunIndicator::None => None,
                    };
                    if let Some(c) = dot_col {
                        p.circle(ov_r.w - 16.0, ry + row_h * 0.5, 3.2, c);
                    }
                }
            });
        }

        self.overflow_state = Some(OpenOverflowState {
            view,
            keys,
            hovered_idx: if animate_open { None } else { prev_hover },
            paint_sig: osig,
        });
    }

    pub fn close_overflow(&mut self, motion: Motion) -> Vec<(Rect, f32)> {
        if self.overflow_state.take().is_some() {
            let _ = self.overflow_hover.hide(Duration::ZERO);
            self.overflow_glass.pop_out(
                motion
                    .content_out()
                    .max(crate::appearance::duration(motion, 85)),
            );
        }
        self.current_input_regions()
    }

    pub fn hit_overflow(&self, pt_dip: (f32, f32)) -> Option<String> {
        self.overflow_state.as_ref()?.hit(pt_dip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::taskbar::{compute_taskbar_layout, ClockMetrics};

    fn view(kind: TaskbarListKind, requested: usize) -> TaskbarList {
        let bar =
            compute_taskbar_layout(640., 460., 2.25, &[], ClockMetrics::estimated(2.25, 10, 8));
        TaskbarList::new(&bar, 320., 41, 2.25, kind, requested)
    }

    #[test]
    fn button_clicks_never_resolve_to_application_keys() {
        for requested in [0, 2, usize::MAX] {
            let view = view(TaskbarListKind::Overflow, requested);
            let footer = view.footer.unwrap();
            let pager = Pager::centered(footer, view.page.count);
            let ov = OpenOverflowState {
                keys: view
                    .page
                    .items
                    .clone()
                    .map(|i| format!("key-{i}"))
                    .collect(),
                view,
                hovered_idx: None,
                paint_sig: 0,
            };
            for (r, step) in [(pager.previous, -1), (pager.counter, 0), (pager.next, 1)] {
                let point = (r.cx(), r.cy());
                assert_eq!(pager_step(&ov.view, point), Some(step));
                assert_eq!(ov.hit(point), None);
            }
            for i in ov.view.page.items.clone() {
                let r = ov.view.row(i).unwrap();
                let point = (r.cx(), r.cy());
                assert_eq!(ov.hit(point), Some(format!("key-{i}")));
                assert_eq!(pager_step(&ov.view, point), None);
            }
        }
    }

    #[test]
    fn command_rows_follow_absolute_indices_on_later_pages() {
        let view = view(TaskbarListKind::Menu { label_width: 64. }, usize::MAX);
        assert!(view.page.items.start > 0);
        let menu = OpenMenuState {
            items: (0..41)
                .map(|i| TaskbarMenuItem {
                    label: i.to_string(),
                    cmd: TaskbarMenuCmd::FocusWindow(i),
                    destructive: false,
                    active_mark: false,
                    separator_before: false,
                })
                .collect(),
            view,
            anchor: 320.,
            label_width: 64.,
            hovered_idx: None,
        };
        for i in menu.view.page.items.clone() {
            let r = menu.view.row(i).unwrap();
            assert_eq!(
                menu.hit((r.cx(), r.cy())),
                Some(TaskbarMenuCmd::FocusWindow(i as isize))
            );
        }
        let r = menu.view.footer.unwrap();
        assert_eq!(menu.hit((r.cx(), r.cy())), None);
    }
}
