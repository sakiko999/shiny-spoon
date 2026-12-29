use deck_core::edit::{get_app, get_folder, reorder_dock_pin, EditError, EditTarget};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot};

fn app(target: &str) -> AppItem {
    AppItem {
        id: "duplicate".into(),
        name: "Editor".into(),
        target: AppTarget::ShellApp {
            aumid: target.into(),
        },
        icon_path: None,
        accent_hex: None,
    }
}
const PIN: ItemLocation = ItemLocation::Dock { index: 0 };
const TILE: ItemLocation = ItemLocation::PageSlot { page: 0, slot: 0 };
const FOLDER: ItemLocation = ItemLocation::PageSlot { page: 0, slot: 1 };
const CHILD: ItemLocation = ItemLocation::FolderItem {
    page: 0,
    folder: 1,
    item: 0,
};

fn populated() -> Board {
    let mut board = Board::default();
    board.dock.extend([app("A"), app("B")]);
    board.pages[0].slots = vec![
        Slot::App(app("C")),
        Slot::Folder(FolderItem {
            id: "duplicate".into(),
            name: "Tools".into(),
            size: FolderSize::Medium,
            items: vec![app("D"), app("E")],
        }),
    ];
    board
}

fn check_stale(target: &EditTarget, board: &mut Board) {
    let snapshot = board.clone();
    assert_eq!(
        target.save(board, "Renamed", Some("icon.png".into())),
        Err(EditError::Changed)
    );
    assert_eq!(*board, snapshot);
    assert!(!target.remove(board));
    assert_eq!(*board, snapshot);
}

#[test]
fn editing_a_reordered_pin_must_not_change_the_replacement() {
    let mut board = populated();
    let target = EditTarget::capture(&board, PIN).unwrap();
    assert!(reorder_dock_pin(&mut board, 0, 1));
    check_stale(&target, &mut board);
    board.dock.clear();
    check_stale(&target, &mut board);
    assert!(EditTarget::capture(&board, PIN).is_none());
}

#[test]
fn changed_contents_or_parent_identity_invalidate_a_stale_entry_even_with_duplicate_ids() {
    let mut board = populated();
    let folder = EditTarget::capture(&board, FOLDER).unwrap();
    let child = EditTarget::capture(&board, CHILD).unwrap();
    let tile = EditTarget::capture(&board, TILE).unwrap();
    let Slot::Folder(f) = &mut board.pages[0].slots[1] else {
        unreachable!()
    };
    f.items.swap(0, 1);
    check_stale(&folder, &mut board);
    check_stale(&child, &mut board);
    board.pages[0].slots[0] = Slot::App(app("Replacement"));
    check_stale(&tile, &mut board);
    board = populated();
    board.pages[0].id = "new-page".into();
    for target in [folder, child, tile] {
        check_stale(&target, &mut board);
    }
    assert!(EditTarget::capture(
        &board,
        ItemLocation::FolderItem {
            page: 0,
            folder: 1,
            item: 2
        }
    )
    .is_none());
    assert!(EditTarget::capture(
        &board,
        ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item: 0
        }
    )
    .is_none());
}

#[test]
fn a_valid_edit_updates_only_the_chosen_entry_and_refuses_a_second_stale_operation() {
    for loc in [PIN, TILE, FOLDER, CHILD] {
        let mut board = populated();
        let target = EditTarget::capture(&board, loc).unwrap();
        let original = board.clone();
        assert_eq!(
            target.save(&mut board, "  ", Some("icon.png".into())),
            Err(EditError::EmptyName)
        );
        assert_eq!(board, original);
        assert_eq!(
            target.save(&mut board, "  新名称  ", Some("icon.png".into())),
            Ok(loc)
        );
        if loc == FOLDER {
            let folder = get_folder(&board, 0, 1).unwrap();
            assert_eq!(folder.name, "新名称");
            assert_eq!(folder.items, get_folder(&original, 0, 1).unwrap().items);
        } else {
            let updated = get_app(&board, loc).unwrap();
            assert_eq!(updated.name, "新名称");
            assert_eq!(updated.icon_path.as_deref(), Some("icon.png"));
            assert_eq!(updated.target, get_app(&original, loc).unwrap().target);
        }
        check_stale(&target, &mut board);
        let active = EditTarget::capture(&board, loc).unwrap();
        assert!(active.remove(&mut board));
        check_stale(&active, &mut board);
    }
}

#[test]
fn changes_to_a_different_slot_do_not_block_saving_or_clearing_an_icon() {
    let mut board = populated();
    board.dock[0].icon_path = Some("old.png".into());
    let pin = EditTarget::capture(&board, PIN).unwrap();
    board.dock[1].name = "Other".into();
    board.pages[0].slots.remove(0);
    assert_eq!(pin.save(&mut board, "Editor", None), Ok(PIN));
    assert_eq!(board.dock[0], app("A"));
    assert_eq!(board.dock[1].name, "Other");
}
