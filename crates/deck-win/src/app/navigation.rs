//! Keyboard focus is positional and bound to the visible launch target.
use super::App;
use deck_core::edit::{get_app, get_folder};
use deck_core::layout::{pack_page_slots, ScreenLayout};
use deck_core::{Board, ItemLocation, Rect};

type Target = (ItemLocation, Rect);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Focus {
    loc: ItemLocation,
    identity: Identity,
}

#[derive(Clone, Debug, PartialEq)]
enum Identity {
    App(String, String),
    Folder(String, String),
}

impl Focus {
    fn capture(board: &Board, loc: ItemLocation) -> Option<Self> {
        let identity = if let Some(app) = get_app(board, loc) {
            Identity::App(app.id.clone(), app.dedup_key())
        } else if let ItemLocation::PageSlot { page, slot } = loc {
            let folder = get_folder(board, page, slot)?;
            Identity::Folder(folder.id.clone(), folder.name.clone())
        } else {
            return None;
        };
        Some(Self { loc, identity })
    }

    fn position(&self, board: &Board, items: &[Target]) -> Option<usize> {
        if Self::capture(board, self.loc)?.identity != self.identity {
            return None;
        }
        items.iter().position(|(loc, _)| *loc == self.loc)
    }
}

fn targets(
    l: &ScreenLayout,
    board: &Board,
    page: usize,
    open: Option<(usize, usize)>,
    folder_page: usize,
) -> Vec<Target> {
    if let Some((page, folder)) = open {
        let Some(f) = get_folder(board, page, folder) else {
            return Vec::new();
        };
        let len = f.items.len();
        let modal = l.folder_modal_rect(len);
        return l
            .folder_page(len, folder_page)
            .items
            .map(|item| {
                (
                    ItemLocation::FolderItem { page, folder, item },
                    l.folder_item_rect(modal, item, len),
                )
            })
            .collect();
    }
    let Some(contents) = board.pages.get(page) else {
        return Vec::new();
    };
    let mut visible: Vec<_> = pack_page_slots(&contents.slots, l.cols, l.rows)
        .into_iter()
        .map(|p| {
            let bounds = if p.span_w > 1 || p.span_h > 1 {
                l.card_rect(&p)
            } else {
                l.tile_rect_in(l.placed_rect(&p))
            };
            (
                ItemLocation::PageSlot {
                    page,
                    slot: p.slot_idx,
                },
                bounds,
            )
        })
        .collect();
    if l.show_dock {
        visible.extend(
            (0..board.dock.len().min(l.dock_len))
                .map(|index| (ItemLocation::Dock { index }, l.dock_hit_rect(index))),
        );
    }
    visible
}

fn step(items: &[Target], selected: Option<usize>, key: u16, reverse: bool) -> Option<usize> {
    let last = items.len().checked_sub(1)?;
    let Some(index) = selected.filter(|i| *i <= last) else {
        return Some(if key == 0x23 || (key == 0x09 && reverse) {
            last
        } else {
            0
        });
    };
    match key {
        0x09 if reverse => return Some(index.checked_sub(1).unwrap_or(last)),
        0x09 => return Some((index + 1) % items.len()),
        0x24 => return Some(0),
        0x23 => return Some(last),
        _ => {}
    }
    let current = items[index].1;
    let distance = |r: Rect| {
        let dx = r.cx() - current.cx();
        let dy = r.cy() - current.cy();
        let (along, across) = match key {
            0x25 => (-dx, dy),
            0x26 => (-dy, dx),
            0x27 => (dx, dy),
            0x28 => (dy, dx),
            _ => return None,
        };
        (along > 0.5).then_some(along * along + 3.0 * across * across)
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(i, (_, r))| distance(*r).map(|d| (i, d)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
        .or(Some(index))
}

impl App {
    pub(super) fn clear_navigation(&mut self) {
        self.dirty |= self.key_focus.take().is_some();
    }

    fn visible_targets(&self) -> Vec<Target> {
        targets(
            &self.scene.layout,
            &self.board,
            self.current_page,
            self.open_folder,
            self.folder_page,
        )
    }

    pub(super) fn focus_bounds(&self) -> Option<Rect> {
        let focus = self.key_focus.as_ref()?;
        if self.drawer.is_some()
            || self.context_menu.is_some()
            || !self.search_query.is_empty()
            || self.dragging.is_some()
        {
            return None;
        }
        let items = self.visible_targets();
        Some(items[focus.position(&self.board, &items)?].1)
    }

    fn set_focus(&mut self, loc: Option<ItemLocation>) {
        self.key_focus = loc.and_then(|loc| Focus::capture(&self.board, loc));
        self.search_focused = false;
        self.dirty = true;
    }

    pub(super) fn focus_first_tile(&mut self) {
        self.set_focus(self.visible_targets().first().map(|v| v.0));
    }

    pub(super) fn navigation_key(&mut self, vk: u16) -> bool {
        if self.session_locked || !matches!(vk, 0x08 | 0x09 | 0x0d | 0x1b | 0x21..=0x28 | 0x5d) {
            return false;
        }
        if matches!(vk, 0x08 | 0x1b) {
            if let Some((page, slot)) = self.open_folder.take() {
                self.set_focus(Some(ItemLocation::PageSlot { page, slot }));
                return true;
            }
            if self.key_focus.is_some() {
                self.clear_navigation();
                return true;
            }
            return false;
        }
        if matches!(vk, 0x21 | 0x22) {
            let delta = if vk == 0x21 { -1 } else { 1 };
            if self.open_folder.is_some() {
                self.step_folder(delta);
            } else {
                self.current_page = self
                    .current_page
                    .saturating_add_signed(delta)
                    .min(self.board.pages.len().saturating_sub(1));
            }
            self.set_focus(self.visible_targets().first().map(|v| v.0));
            return true;
        }
        // Left/right without a selection retain the original page shortcuts.
        if self.key_focus.is_none() && matches!(vk, 0x25 | 0x27) {
            return false;
        }
        let items = self.visible_targets();
        let selected = self
            .key_focus
            .as_ref()
            .and_then(|focus| focus.position(&self.board, &items));
        if matches!(vk, 0x0d | 0x5d) {
            let Some((loc, bounds)) = selected.map(|i| items[i]) else {
                self.clear_navigation();
                return false;
            };
            if vk == 0x5d {
                self.open_item_context_menu(loc, (bounds.cx(), bounds.cy()));
            } else if let Some(item) = get_app(&self.board, loc).cloned() {
                self.launch_and_maybe_demote(&item);
            } else if let ItemLocation::PageSlot { page, slot } = loc {
                self.show_folder(page, slot);
                self.set_focus(self.visible_targets().first().map(|v| v.0));
            }
        } else {
            let reverse = vk == 0x09
                && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0 };
            let next = step(&items, selected, vk, reverse);
            self.set_focus(next.map(|i| items[i].0));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::{AppItem, AppTarget, FolderItem, FolderSize, Slot};

    fn app(name: &str) -> AppItem {
        AppItem {
            id: "repeat".into(),
            name: name.into(),
            target: AppTarget::ShellApp { aumid: name.into() },
            icon_path: None,
            accent_hex: None,
        }
    }

    #[test]
    fn tab_wraps_and_focus_rejects_reused_slots() {
        let mut b = Board::default();
        b.pages[0].slots = vec![Slot::App(app("one")), Slot::App(app("two"))];
        b.dock.push(app("three"));
        let l = ScreenLayout::compute(1440., 900., 6, 4, 64., 1, 1);
        let items = targets(&l, &b, 0, None, 0);
        assert_eq!(items.len(), 3);
        assert_eq!(step(&items, None, 0x09, false), Some(0));
        assert_eq!(step(&items, None, 0x09, true), Some(2));
        assert_eq!(step(&items, Some(2), 0x09, false), Some(0));
        assert_eq!(step(&items, Some(0), 0x27, false), Some(1));
        assert_eq!(step(&items, Some(1), 0x28, false), Some(2));
        let focus = Focus::capture(&b, items[0].0).unwrap();
        assert_eq!(focus.position(&b, &items), Some(0));
        b.pages[0].slots.swap(0, 1);
        assert_eq!(focus.position(&b, &items), None);
        assert_eq!(step(&[], None, 0x09, true), None);
    }
    #[test]
    fn open_folder_never_exposes_desktop_or_other_pages_to_enter() {
        let mut b = Board::default();
        b.pages[0].slots.push(Slot::Folder(FolderItem {
            id: "f".into(),
            name: "Many".into(),
            size: FolderSize::Medium,
            items: (0..200).map(|n| app(&n.to_string())).collect(),
        }));
        b.dock.push(app("pin"));
        let l = ScreenLayout::compute(800., 600., 6, 4, 64., 1, 1);
        let first = targets(&l, &b, 0, Some((0, 0)), 0);
        let last = targets(&l, &b, 0, Some((0, 0)), usize::MAX);
        let focus = Focus::capture(&b, first[0].0).unwrap();
        assert_eq!(focus.position(&b, &last), None);
        assert!(matches!(
            last.last().unwrap().0,
            ItemLocation::FolderItem { item: 199, .. }
        ));
        assert!(targets(&l, &b, 0, Some((4, 5)), 0).is_empty());
    }
}
