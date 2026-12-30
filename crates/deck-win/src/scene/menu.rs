//! Desktop context menu. Painting, hover and commit use the same visible rows.
use super::{px, Align, ContextCmd, Hasher64, Motion, Pager, Scene, TextStyle, Vector3};
use crate::window::MouseBtn;
use deck_core::layout::{ContextList, ListMove, ScreenLayout};

type Item = (String, ContextCmd, bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Row(usize),
    Page(isize),
}

pub(crate) struct ContextMenuState {
    origin: (f32, f32),
    label_width: f32,
    items: Vec<Item>,
    selected: usize,
    pressed: Option<Hit>,
}

impl ContextMenuState {
    fn new(origin: (f32, f32), label_width: f32, items: Vec<Item>) -> Self {
        Self {
            origin,
            label_width,
            items,
            selected: 0,
            pressed: None,
        }
    }

    fn list(&self, layout: &ScreenLayout) -> ContextList {
        layout.context_menu(
            self.origin,
            self.label_width,
            self.items.len(),
            self.selected,
        )
    }

    fn hit(&self, l: &ScreenLayout, pt: (f32, f32)) -> Option<Hit> {
        let list = self.list(l);
        for i in list.page.items.clone() {
            if list.row(i)?.contains(pt.0, pt.1) {
                return Some(Hit::Row(i));
            }
        }
        let pager = Pager::centered(list.footer?, list.page.count);
        for (rect, step) in [(pager.previous, -1), (pager.next, 1)] {
            if list.page.step(step) != list.page.index && rect.contains(pt.0, pt.1) {
                return Some(Hit::Page(step));
            }
        }
        None
    }

    pub fn hover(&mut self, l: &ScreenLayout, pt: (f32, f32)) -> bool {
        if self.pressed.is_none() {
            if let Some(Hit::Row(index)) = self.hit(l, pt) {
                return std::mem::replace(&mut self.selected, index) != index;
            }
        }
        false
    }

    pub fn press(&mut self, l: &ScreenLayout, button: MouseBtn, pt: (f32, f32)) -> bool {
        self.cancel();
        if button != MouseBtn::Left {
            return false;
        }
        self.pressed = self.hit(l, pt);
        if let Some(Hit::Row(index)) = self.pressed {
            self.selected = index;
        }
        // An inactive arrow or empty space on the last page consumes the press.
        self.list(l).area.contains(pt.0, pt.1)
    }

    pub fn release(&mut self, l: &ScreenLayout, pt: (f32, f32)) -> Option<ContextCmd> {
        let pressed = self.pressed.take()?;
        if self.hit(l, pt)? != pressed {
            return None;
        }
        match pressed {
            Hit::Row(i) => self.items.get(i).map(|item| item.1),
            Hit::Page(step) => {
                self.navigate(l, ListMove::Page(step));
                None
            }
        }
    }

    pub fn cancel(&mut self) {
        self.pressed = None;
    }

    pub fn command(&self) -> Option<ContextCmd> {
        if self.pressed.is_some() {
            return None;
        }
        self.items.get(self.selected).map(|item| item.1)
    }

    pub fn navigate(&mut self, l: &ScreenLayout, movement: ListMove) {
        self.cancel();
        if let Some(index) = self.list(l).navigate(movement) {
            self.selected = index;
        }
    }
}

impl Scene {
    pub(crate) fn context_menu(&self, origin: (f32, f32), items: Vec<Item>) -> ContextMenuState {
        let size = self.layout.typo.menu_text_size;
        let width = items
            .iter()
            .map(|item| self.gfx.shared.measure(&item.0, size, 500, None).0)
            .fold(0f32, f32::max);
        ContextMenuState::new(origin, width, items)
    }

    pub(super) fn sync_menu(&mut self, menu: Option<&ContextMenuState>, motion: Motion) {
        let Some(menu) = menu else {
            self.menu_glass
                .pop_out(crate::appearance::duration(motion, 90));
            self.menu_sig = 0;
            return;
        };
        let list = menu.list(&self.layout);
        let area = list.area;
        let k = self.scale;
        let pal = self.pal;
        let size = self.layout.typo.menu_text_size;
        let mut hash = Hasher64::new();
        for v in [area.x, area.y, area.w, area.h, k, size] {
            hash.mix_f32(v);
        }
        hash.mix_u64(list.selected as u64);
        hash.mix_u64(list.page.count as u64);
        hash.mix_u64(list.page.index as u64);
        hash.mix_color(pal.text);
        hash.mix_color(pal.bad);
        hash.mix_color(pal.well);
        for (label, _, destructive) in &menu.items[list.page.items.clone()] {
            hash.mix_str(label);
            hash.mix_bool(*destructive);
        }
        let sig = hash.finish();
        if self.menu_sig == sig && !self.menu_layer.stale() {
            return;
        }
        self.menu_glass.jump(area, 14., k);
        if self.menu_sig == 0 {
            let _ = self
                .menu_glass
                .glass
                .pop_in((menu.origin.0 * k, menu.origin.1 * k), motion.popover());
        }
        self.menu_sig = sig;
        let mp = px(area, k);
        let _ = self.menu_layer.visual.SetOffset(Vector3 {
            X: mp.x,
            Y: mp.y,
            Z: 0.,
        });
        let _ = self.menu_layer.paint(area.w, area.h, k, |p| {
            for index in list.page.items.clone() {
                let (label, _, destructive) = &menu.items[index];
                let row = list.row(index).unwrap().offset(-area.x, -area.y);
                if list.selected == index {
                    p.fill(row.inset(1., 1.), 8., pal.well);
                }
                p.text(
                    label,
                    row.inset(12., 0.),
                    TextStyle {
                        size,
                        weight: 500,
                        align: Align::Left,
                        color: if *destructive { pal.bad } else { pal.text },
                        wrap: false,
                    },
                );
            }
            if let Some(footer) = list.footer {
                Pager::centered(footer, list.page.count).paint(p, area, &list.page, &pal);
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::layout::ScreenLayoutOptions;
    use smooth_shapes::Rect;

    fn menu() -> (ScreenLayout, ContextMenuState) {
        let layout = ScreenLayout::compute_with_options(
            640.,
            460.,
            ScreenLayoutOptions {
                text_scale: 2.25,
                bottom_inset: 110.,
                show_dock: false,
                ..Default::default()
            },
        );
        let mut items = vec![("Open".into(), ContextCmd::Open, false); 8];
        items.push(("Remove Folder".into(), ContextCmd::RemoveItem, true));
        (layout, ContextMenuState::new((620., 400.), 330., items))
    }

    fn center(rect: Rect) -> (f32, f32) {
        (rect.cx(), rect.cy())
    }

    #[test]
    fn destructive_action_requires_a_complete_left_click_on_the_same_row() {
        let (l, mut menu) = menu();
        menu.navigate(&l, ListMove::Last);
        let list = menu.list(&l);
        let remove = center(list.row(8).unwrap());
        for button in [MouseBtn::Right, MouseBtn::Middle] {
            assert!(!menu.press(&l, button, remove));
            assert_eq!(menu.release(&l, remove), None);
        }
        assert!(menu.press(&l, MouseBtn::Left, remove));
        assert_eq!(menu.release(&l, (0., 0.)), None);
        assert!(menu.press(&l, MouseBtn::Left, remove));
        menu.cancel();
        assert_eq!(menu.release(&l, remove), None);
        assert!(menu.press(&l, MouseBtn::Left, remove));
        menu.navigate(&l, ListMove::First);
        menu.navigate(&l, ListMove::Last);
        assert_eq!(menu.release(&l, remove), None);
        assert!(menu.press(&l, MouseBtn::Left, remove));
        assert_eq!(menu.release(&l, remove), Some(ContextCmd::RemoveItem));
        assert_eq!(menu.release(&l, remove), None);
    }

    #[test]
    fn pointer_and_keyboard_move_the_same_selection_across_pages() {
        let (l, mut menu) = menu();
        let list = menu.list(&l);
        let first = center(list.row(0).unwrap());
        let second = center(list.row(1).unwrap());
        assert!(menu.hover(&l, second));
        assert_eq!(menu.selected, 1);
        assert!(menu.press(&l, MouseBtn::Left, first));
        assert_eq!(menu.release(&l, second), None);
        let pager = Pager::centered(list.footer.unwrap(), list.page.count);
        let next = center(pager.next);
        assert!(menu.press(&l, MouseBtn::Left, next));
        assert_eq!(menu.release(&l, next), None);
        assert_eq!(menu.list(&l).page.index, 1);
        menu.navigate(&l, ListMove::Last);
        assert_eq!(menu.command(), Some(ContextCmd::RemoveItem));
        assert_eq!(menu.list(&l).page.step(1), menu.list(&l).page.index);
        let previous = center(pager.previous);
        assert!(menu.press(&l, MouseBtn::Left, previous));
        assert_eq!(menu.command(), None);
        assert_eq!(menu.release(&l, previous), None);
        assert_eq!(menu.command(), Some(ContextCmd::Open));
        menu.navigate(&l, ListMove::First);
        assert_eq!(menu.selected, 0);
        assert!(!menu.press(&l, MouseBtn::Left, (0., 0.)));
    }
}
