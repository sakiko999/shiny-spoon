//! Display identity is separate from the launch target and the saved ID.
//! A pinned copy, two shortcuts and an open card can all show the same app.
use deck_core::{Board, ItemLocation, Slot};
use std::collections::HashSet;

pub(crate) struct TileKeys {
    repeated: HashSet<String>,
}

impl TileKeys {
    pub fn new<'a>(board: &'a Board) -> Self {
        let mut seen = HashSet::new();
        let mut repeated = HashSet::new();
        let mut observe = |id: &'a str| {
            if !seen.insert(id) && !repeated.contains(id) {
                repeated.insert(id.to_owned());
            }
        };
        for slot in board.pages.iter().flat_map(|p| &p.slots) {
            observe(slot.id());
            if let Slot::Folder(f) = slot {
                for app in &f.items {
                    observe(&app.id);
                }
            }
        }
        for app in &board.dock {
            observe(&app.id);
        }
        Self { repeated }
    }

    pub fn page(&self, page: usize, slot: usize, id: &str) -> String {
        self.key(ItemLocation::PageSlot { page, slot }, id, false)
    }

    pub fn key(&self, loc: ItemLocation, id: &str, modal: bool) -> String {
        // Stable for normal moves. Only repeated IDs need positional keys.
        // Modal and inline tiles have separate feedback animations even when
        // both show the same child at the same time.
        if modal {
            if let ItemLocation::FolderItem { page, folder, item } = loc {
                return format!("m{page}/{folder}/{item}/{id}");
            }
        }
        if !self.repeated.contains(id) {
            return format!("i/{id}");
        }
        match loc {
            ItemLocation::PageSlot { page, slot } => format!("p{page}/{slot}/{id}"),
            ItemLocation::FolderItem { page, folder, item } => {
                format!("c{page}/{folder}/{item}/{id}")
            }
            ItemLocation::Dock { index } => format!("d{index}/{id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::{AppItem, AppTarget, FolderItem, FolderSize};

    fn app(id: &str) -> AppItem {
        AppItem {
            id: id.into(),
            name: "Editor".into(),
            target: AppTarget::ShellApp {
                aumid: "editor".into(),
            },
            icon_path: None,
            accent_hex: None,
        }
    }

    #[test]
    fn imported_duplicates_have_distinct_page_child_modal_and_dock_visuals() {
        let mut b = Board::default();
        let card = Slot::Folder(FolderItem {
            id: "a".into(),
            name: "Tools".into(),
            size: FolderSize::Medium,
            items: vec![app("a"), app("a")],
        });
        b.pages[0].slots = vec![Slot::App(app("a")), Slot::App(app("a")), card.clone(), card];
        b.dock = vec![app("a")];
        let before = b.clone();
        let keys = TileKeys::new(&b);
        let mut ids = HashSet::new();
        for slot in 0..4 {
            assert!(ids.insert(keys.page(0, slot, "a")));
            if slot >= 2 {
                for item in 0..2 {
                    let loc = ItemLocation::FolderItem {
                        page: 0,
                        folder: slot,
                        item,
                    };
                    assert!(ids.insert(keys.key(loc, "a", false)));
                    assert!(ids.insert(keys.key(loc, "a", true)));
                }
            }
        }
        assert!(ids.insert(keys.key(ItemLocation::Dock { index: 0 }, "a", false)));
        assert_eq!(ids.len(), 13);
        assert_eq!(b, before);
    }

    #[test]
    fn adding_a_copy_keeps_unrelated_animations_and_avoids_reserved_keys() {
        let mut b = Board::default();
        b.pages[0].slots = vec![
            Slot::App(app("a")),
            Slot::App(app("stable")),
            Slot::App(app("__ov_card")),
            Slot::App(app("p0/0/a")),
        ];
        let original = TileKeys::new(&b);
        let stable = original.page(0, 1, "stable");
        b.pages[0].slots.insert(0, Slot::App(app("a")));
        let after = TileKeys::new(&b);
        assert_eq!(stable, after.page(0, 2, "stable"));
        assert_ne!(after.page(0, 0, "a"), after.page(0, 1, "a"));
        assert_ne!(after.page(0, 0, "a"), after.page(0, 4, "p0/0/a"));
        assert_ne!(after.page(0, 3, "__ov_card"), "__ov_card");
        assert_eq!(
            after.page(0, 1, "a"),
            after.key(ItemLocation::PageSlot { page: 0, slot: 1 }, "a", false)
        );
        b.pages[0].slots.remove(0);
        assert_eq!(TileKeys::new(&b).page(0, 0, "a"), original.page(0, 0, "a"));
    }
}
