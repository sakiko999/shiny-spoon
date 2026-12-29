use deck_core::edit::{
    add_empty_page, create_empty_folder, get_folder, insert_into_folder, merge_into_folder,
    remove_item,
};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Page, Slot};
use std::collections::HashSet;

fn app(id: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: id.into(),
        target: AppTarget::ShellApp { aumid: id.into() },
        icon_path: None,
        accent_hex: None,
    }
}

fn card(id: &str, items: &[&str]) -> Slot {
    Slot::Folder(FolderItem {
        id: id.into(),
        name: "Folder".into(),
        size: FolderSize::Medium,
        items: items.iter().map(|id| app(id)).collect(),
    })
}

fn source() -> ItemLocation {
    ItemLocation::PageSlot { page: 0, slot: 0 }
}

fn two_pages(target: Slot) -> Board {
    let mut b = Board::default();
    b.pages[0].slots.push(Slot::App(app("move")));
    let mut page = Page::new("page-2");
    page.slots.push(target);
    b.pages.push(page);
    b
}

fn full_page() -> Board {
    let mut b = Board::default();
    b.settings.cols = 4;
    b.settings.rows = 3;
    b.pages[0].slots = (0..12).map(|i| Slot::App(app(&format!("a{i}")))).collect();
    b
}

#[test]
fn merge_returns_the_created_card_after_source_page_disappears() {
    let mut b = two_pages(Slot::App(app("target")));
    let pos = merge_into_folder(&mut b, source(), 1, 0, "pair").unwrap();
    assert_eq!(pos, (0, 0));
    assert_eq!(
        get_folder(&b, pos.0, pos.1).unwrap().items,
        [app("target"), app("move")]
    );
}

#[test]
fn insert_returns_the_surviving_page_after_pruning() {
    let mut b = two_pages(card("to", &["old"]));
    let pos = insert_into_folder(&mut b, source(), 1, 0).unwrap();
    assert_eq!(pos, (0, 0));
    assert_eq!(
        get_folder(&b, pos.0, pos.1).unwrap().items,
        [app("old"), app("move")]
    );
}

#[test]
fn an_earlier_duplicate_id_cannot_swallow_the_moving_app() {
    let mut b = Board::default();
    b.pages[0].slots = vec![
        Slot::App(app("move")),
        Slot::App(app("collision")),
        card("collision", &["old"]),
    ];
    let pos = insert_into_folder(&mut b, source(), 0, 2).unwrap();
    assert_eq!(pos, (0, 1));
    assert_eq!(
        get_folder(&b, pos.0, pos.1).unwrap().items,
        [app("old"), app("move")]
    );
    assert_eq!(b.pages[0].slots[0], Slot::App(app("collision")));
}

#[test]
fn merge_targets_exact_coordinates_even_with_duplicate_ids() {
    let mut b = Board::default();
    let mut target = app("shared");
    target.name = "selected".into();
    b.pages[0].slots = vec![
        Slot::App(app("move")),
        Slot::App(app("shared")),
        Slot::App(target.clone()),
    ];
    let pos = merge_into_folder(&mut b, source(), 0, 2, "pair").unwrap();
    assert_eq!(pos, (0, 1));
    assert_eq!(
        get_folder(&b, pos.0, pos.1).unwrap().items,
        [target, app("move")]
    );
}

#[test]
fn dead_or_self_drops_are_noops() {
    let mut b = Board::default();
    b.pages[0].slots = vec![card("folder", &["one"]), Slot::App(app("other"))];
    let original = b.clone();
    for item in [0, 99] {
        let from = ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item,
        };
        assert_eq!(insert_into_folder(&mut b, from, 0, 0), None);
        assert_eq!(b, original);
    }
    let item = ItemLocation::PageSlot { page: 0, slot: 1 };
    assert_eq!(merge_into_folder(&mut b, item, 0, 1, ""), None);
    assert_eq!(merge_into_folder(&mut b, item, 1, 9, ""), None);
    assert_eq!(insert_into_folder(&mut b, item, 0, 1), None);
    assert_eq!(b, original);
}

#[test]
fn emptied_source_folder_shifts_only_later_slots_on_the_same_page() {
    let mut b = Board::default();
    b.pages[0].slots = vec![card("one", &["move"]), card("two", &["old"])];
    let from = ItemLocation::FolderItem {
        page: 0,
        folder: 0,
        item: 0,
    };
    assert_eq!(insert_into_folder(&mut b, from, 0, 1), Some((0, 0)));
    assert_eq!(
        get_folder(&b, 0, 0).unwrap().items,
        [app("old"), app("move")]
    );
}

#[test]
fn overflowing_new_and_merged_folders_report_their_actual_page() {
    let mut b = full_page();
    let pos = create_empty_folder(&mut b, 0, "new", FolderSize::Medium);
    assert_eq!(pos, (1, 0));
    assert_eq!(get_folder(&b, pos.0, pos.1).unwrap().name, "new");
    let mut b = full_page();
    b.dock.push(app("dock"));
    let pos = merge_into_folder(&mut b, ItemLocation::Dock { index: 0 }, 0, 11, "pair").unwrap();
    assert_eq!(pos, (1, 0));
    assert_eq!(
        get_folder(&b, pos.0, pos.1).unwrap().items,
        [app("a11"), app("dock")]
    );
}

#[test]
fn new_page_ids_remain_unique_after_a_gap() {
    let mut b = two_pages(Slot::App(app("stay")));
    assert!(remove_item(&mut b, source()));
    add_empty_page(&mut b);
    let unique: HashSet<_> = b.pages.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(unique.len(), b.pages.len());
}

#[test]
fn generated_folder_ids_do_not_alias_existing_slots() {
    let mut b = Board::default();
    let occupied = deck_core::make_id("folder", "new-0-1");
    b.pages[0].slots.push(Slot::App(app(&occupied)));
    let (p, s) = create_empty_folder(&mut b, 0, "new", FolderSize::Compact);
    assert_eq!((p, s), (0, 1));
    assert_ne!(get_folder(&b, p, s).unwrap().id, occupied);
}
