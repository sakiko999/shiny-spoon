use deck_core::search::search_apps;
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot};

fn item(id: &str, name: &str, target: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: name.into(),
        target: AppTarget::ShellApp {
            aumid: target.into(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

#[test]
fn best_alias_and_source_survive_all_source_permutations_and_result_limits() {
    for (query, names) in [
        ("  EDIT ", ["Edit", "Editor", "Quick Edit", "Ed it"]),
        ("\u{3000}编辑 ", ["编辑", "编辑器", "快速 编辑", "编 辑"]),
    ] {
        let mut checked = 0;
        for a in 0..4 {
            for b in 0..4 {
                for c in 0..4 {
                    if a == b || a == c || b == c {
                        continue;
                    }
                    let order = [a, b, c, 6 - a - b - c];
                    let [dock, loose, child, installed] =
                        order.map(|i| item(&format!("alias-{i}"), names[i], "shared"));
                    let mut board = Board::default();
                    board.dock.push(dock);
                    board.pages[0].slots = vec![
                        Slot::App(loose),
                        Slot::Folder(FolderItem {
                            id: "folder".into(),
                            name: "Tools".into(),
                            size: FolderSize::Medium,
                            items: vec![child],
                        }),
                    ];
                    let catalog = [
                        item("first", names[1], "first"),
                        installed,
                        item("second", names[2], "second"),
                        item("third", names[3], "third"),
                    ];
                    let full = search_apps(&board, &catalog, query, usize::MAX);
                    assert_eq!(
                        full.iter().map(|r| r.item.id.as_str()).collect::<Vec<_>>(),
                        ["alias-0", "first", "second", "third"],
                        "query={query:?} order={order:?}"
                    );
                    let source = order.iter().position(|n| *n == 0).unwrap();
                    let expected = [
                        (Some(ItemLocation::Dock { index: 0 }), Some("Dock")),
                        (Some(ItemLocation::PageSlot { page: 0, slot: 0 }), None),
                        (
                            Some(ItemLocation::FolderItem {
                                page: 0,
                                folder: 1,
                                item: 0,
                            }),
                            Some("Tools"),
                        ),
                        (None, Some("Installed")),
                    ];
                    assert_eq!(
                        (full[0].location, full[0].folder_name.as_deref()),
                        expected[source],
                        "{order:?}"
                    );
                    for limit in 0..=6 {
                        let short = search_apps(&board, &catalog, query, limit);
                        assert_eq!(
                            short,
                            full[..limit.min(full.len())],
                            "query={query:?} order={order:?} limit={limit}"
                        );
                    }
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 24);
    }
}
