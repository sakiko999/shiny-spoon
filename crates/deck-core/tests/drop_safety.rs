use deck_core::edit::{add_empty_page, move_slot, move_to_dock};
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
