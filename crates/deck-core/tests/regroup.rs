use deck_core::edit::{
    create_empty_folder, pin_app_to_dock, populate_initial_board, regroup_board_into_folders,
};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, Slot};

fn alias(id: &str, name: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: name.into(),
        target: AppTarget::ShellApp {
            aumid: "same.application".into(),
        },
        icon_path: Some(format!("{id}.ico")),
        accent_hex: Some("#bada55".into()),
    }
}

fn existing_items(board: &Board) -> Vec<AppItem> {
    let mut items = Vec::new();
    for slot in board.pages.iter().flat_map(|p| &p.slots) {
        match slot {
            Slot::App(a) => items.push(a.clone()),
            Slot::Folder(f) => items.extend(f.items.iter().cloned()),
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    items
}

#[test]
fn regrouping_keeps_independent_pins_and_renamed_aliases() {
    let mut board = Board::default();
    let first = alias("one", "Editor");
    board.pages[0].slots = vec![
        Slot::App(first.clone()),
        Slot::Folder(FolderItem {
            id: "work".into(),
            name: "Work".into(),
            size: FolderSize::Wide,
            items: vec![alias("two", "写作"), alias("three", "Notes")],
        }),
    ];
    assert!(pin_app_to_dock(&mut board, first));
    let pinned = board.dock.clone();
    let items = existing_items(&board);
    for _ in 0..2 {
        regroup_board_into_folders(&mut board);
        assert_eq!(existing_items(&board), items);
        assert_eq!(board.dock, pinned);
    }
}

#[test]
fn regrouping_does_not_delete_empty_user_created_cards() {
    let mut board = Board::default();
    create_empty_folder(&mut board, 0, "Later", FolderSize::Strip);
    let empty = board.pages[0].slots[0].clone();
    board.pages[0].slots.push(Slot::App(alias("a", "Browser")));
    regroup_board_into_folders(&mut board);
    assert!(board
        .pages
        .iter()
        .flat_map(|p| &p.slots)
        .any(|s| s == &empty));
    let once = board.clone();
    regroup_board_into_folders(&mut board);
    assert_eq!(board, once);
}

#[test]
fn discovery_still_removes_duplicates_on_first_launch() {
    let mut board = Board::default();
    populate_initial_board(&mut board, vec![alias("a", "One"), alias("b", "Two")]);
    assert_eq!(existing_items(&board).len() + board.dock.len(), 1);
}

#[test]
fn generated_folder_does_not_replace_a_preserved_card_with_its_id() {
    let mut b = Board::default();
    let item = alias("x", "Unique Tool");
    let mut blank = deck_core::edit::smart_group_apps(vec![item.clone()]).remove(0);
    blank.items.clear();
    b.pages[0].slots = vec![Slot::Folder(blank.clone()), Slot::App(item)];
    regroup_board_into_folders(&mut b);
    assert_eq!(b.pages[0].slots.len(), 2);
    assert_eq!(b.pages[0].slots[0], Slot::Folder(blank));
    assert_ne!(b.pages[0].slots[0].id(), b.pages[0].slots[1].id());
}
