use deck_core::{
    edit::{get_app, move_slot, reorder_dock_pin, reorder_in_folder, EditError, EditTarget},
    search::search_apps,
    AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot,
};
use std::collections::BTreeMap;

fn shortcut(profile: &str) -> AppItem {
    AppItem {
        id: "same-import-id".into(),
        name: "Studio 工作台".into(),
        target: AppTarget::Executable {
            path: r"C:\Studio\app.exe".into(),
            args: profile.into(),
            workdir: r"C:\Studio".into(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn check(board: &Board, expected: &[&str]) -> BTreeMap<String, ItemLocation> {
    let mut by_profile = BTreeMap::new();
    for hit in search_apps(board, &[], "工作台", 24) {
        let location = hit.location.unwrap();
        assert_eq!(get_app(board, location), Some(&hit.item));
        let AppTarget::Executable { args, .. } = hit.item.target else {
            panic!("unexpected target")
        };
        assert!(expected.contains(&args.as_str()));
        assert!(by_profile.insert(args, location).is_none());
    }
    assert_eq!(by_profile.len(), expected.len());
    by_profile
}

#[test]
fn stale_editors_do_not_follow_reused_positions_when_search_moves() {
    let mut board = Board {
        dock: vec![shortcut("A"), shortcut("a")],
        ..Board::default()
    };
    board.pages[0].slots = vec![
        Slot::App(shortcut("B")),
        Slot::App(shortcut("b")),
        Slot::Folder(FolderItem {
            id: "card".into(),
            name: "Shortcuts".into(),
            size: FolderSize::Medium,
            items: vec![shortcut("C"), shortcut("c")],
        }),
    ];
    let profiles = ["A", "a", "B", "b", "C", "c"];
    let before = check(&board, &profiles);
    let drafts = ["A", "B", "C"].map(|name| EditTarget::capture(&board, before[name]).unwrap());
    assert!(reorder_dock_pin(&mut board, 1, 0));
    assert!(move_slot(&mut board, 0, 1, 0, 0));
    assert!(reorder_in_folder(&mut board, 0, 2, 1, 0));
    let after = check(&board, &profiles);
    let unchanged = board.clone();
    for (draft, profile) in drafts.iter().zip(["A", "B", "C"]) {
        assert_ne!(before[profile], after[profile]);
        assert_eq!(
            draft.save(&mut board, "other", None),
            Err(EditError::Changed)
        );
        assert!(!draft.remove(&mut board));
        assert_eq!(board, unchanged);
    }
    let page = EditTarget::capture(&board, after["B"]).unwrap();
    page.save(&mut board, "工作台 · renamed", None).unwrap();
    let found = search_apps(&board, &[], "renamed", 24);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].location, Some(after["B"]));
    assert_eq!(found[0].item.target, shortcut("B").target);
    let current = check(&board, &profiles);
    let card = EditTarget::capture(&board, current["C"]).unwrap();
    let lower = EditTarget::capture(&board, current["c"]).unwrap();
    assert!(lower.remove(&mut board));
    let after_dissolution = check(&board, &["A", "a", "B", "b", "C"]);
    assert!(matches!(
        after_dissolution["C"],
        ItemLocation::PageSlot { .. }
    ));
    let remaining = board.clone();
    assert!(!card.remove(&mut board));
    assert_eq!(
        card.save(&mut board, "obsolete", None),
        Err(EditError::Changed)
    );
    assert_eq!(board, remaining);
}
