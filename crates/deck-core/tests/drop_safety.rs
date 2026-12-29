use deck_core::edit::{add_empty_page, drop_into_page, move_slot, move_to_dock};
use deck_core::{
    AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot, MAX_DOCK_ITEMS,
};

fn app(id: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: id.into(),
        target: AppTarget::ShellApp { aumid: id.into() },
        icon_path: None,
        accent_hex: None,
    }
}
fn folder_board() -> Board {
    let mut b = Board::default();
    b.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "folder".into(),
        name: "Tools".into(),
        size: FolderSize::Wide,
        items: vec![app("A"), app("B")],
    }));
    add_empty_page(&mut b);
    b
}
const CHILD: ItemLocation = ItemLocation::FolderItem {
    page: 0,
    folder: 0,
    item: 0,
};

#[test]
fn full_dock_append_cannot_dissolve_the_source_folder() {
    let mut b = folder_board();
    b.dock = (0..MAX_DOCK_ITEMS)
        .map(|i| app(&format!("pin-{i}")))
        .collect();
    let before = b.clone();
    for dest in [MAX_DOCK_ITEMS, usize::MAX] {
        assert!(!move_to_dock(&mut b, CHILD, dest));
        assert_eq!(b, before);
    }
    assert!(move_to_dock(&mut b, CHILD, MAX_DOCK_ITEMS - 1));
    assert_eq!(b.dock.last().unwrap().id, "A");
    assert_eq!(b.pages[0].slots[0].id(), "B");
    assert_eq!(
        b.pages[0].slots[1].id(),
        format!("pin-{}", MAX_DOCK_ITEMS - 1)
    );
}

#[test]
fn second_pin_of_the_same_launch_target_preserves_both_copies() {
    let mut b = folder_board();
    let mut pin = app("a");
    pin.id = "alternate".into();
    b.dock.push(pin);
    let before = b.clone();
    assert!(!move_to_dock(&mut b, CHILD, 0));
    assert_eq!(b, before);
    assert!(move_to_dock(
        &mut b,
        ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item: 1
        },
        0
    ));
    assert_eq!(b.dock[0].id, "B");
    assert_eq!(b.pages[0].slots[0].id(), "A");
}

#[test]
fn dropping_in_the_existing_gap_never_prunes_a_user_page() {
    let mut b = folder_board();
    b.pages[0].slots.push(Slot::App(app("C")));
    let before = b.clone();
    for (slot, gap) in [(0, 0), (0, 1), (1, 2), (1, usize::MAX)] {
        assert!(!move_slot(&mut b, 0, slot, 0, gap));
        assert_eq!(b, before);
    }
    assert!(move_slot(&mut b, 0, 0, 0, 2));
    assert_eq!(b.pages[0].slots[0].id(), "C");
}

#[test]
fn stale_destinations_cannot_create_intervening_blank_pages() {
    let mut b = folder_board();
    let before = b.clone();
    assert!(!move_slot(&mut b, 0, 0, 3, 0));
    assert_eq!(b, before);
}

#[test]
fn moved_slot_follows_pruning_even_if_a_later_page_survives() {
    let mut b = Board::default();
    b.pages[0].slots.push(Slot::App(app("moving")));
    for id in ["same", "trailing"] {
        let page = add_empty_page(&mut b);
        b.pages[page].slots.push(Slot::App(app(id)));
    }
    let source = ItemLocation::PageSlot { page: 0, slot: 0 };
    assert_eq!(drop_into_page(&mut b, source, 1, 1), Some((0, 1)));
    assert_eq!(b.pages[0].slots[1].id(), "moving");
    assert_eq!(b.pages[1].slots[0].id(), "trailing");
}

#[test]
fn duplicate_id_from_dock_follows_overflow_instead_of_the_first_alias() {
    let mut b = Board::default();
    b.settings.cols = 4;
    b.settings.rows = 3;
    b.pages[0].slots = (0..12).map(|i| Slot::App(app(&i.to_string()))).collect();
    let mut moved = app("0");
    moved.name = "different copy".into();
    b.dock.push(moved.clone());
    let source = ItemLocation::Dock { index: 0 };
    assert_eq!(drop_into_page(&mut b, source, 0, 12), Some((1, 0)));
    assert_eq!(b.pages[1].slots[0], Slot::App(moved));
    assert!(b.dock.is_empty());
}

#[test]
fn extracting_a_single_child_keeps_the_original_gap() {
    let mut b = folder_board();
    let Slot::Folder(f) = &mut b.pages[0].slots[0] else {
        panic!()
    };
    f.items.truncate(1);
    b.pages[0]
        .slots
        .extend([Slot::App(app("C")), Slot::App(app("D"))]);
    assert_eq!(drop_into_page(&mut b, CHILD, 0, 2), Some((0, 1)));
    assert_eq!(
        b.pages[0].slots.iter().map(Slot::id).collect::<Vec<_>>(),
        ["C", "A", "D"]
    );
}

#[test]
fn virtual_page_only_materializes_for_an_existing_source() {
    let mut b = folder_board();
    b.pages.truncate(1);
    let before = b.clone();
    for from in [
        ItemLocation::Dock { index: 0 },
        ItemLocation::PageSlot { page: 1, slot: 0 },
        ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item: 99,
        },
    ] {
        assert_eq!(drop_into_page(&mut b, from, 1, 0), None);
        assert_eq!(b, before);
    }
    assert_eq!(drop_into_page(&mut b, CHILD, 1, 0), Some((1, 0)));
    assert_eq!(b.pages[1].slots[0].id(), "A");
    assert_eq!(b.pages[0].slots[0].id(), "B");
}
