use deck_core::edit::{get_app, get_folder, rename_folder};
use deck_core::search::search_apps;
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Page, Slot};

fn item(name: &str, target: &str) -> AppItem {
    AppItem {
        id: format!("id-{name}"),
        name: name.into(),
        target: AppTarget::ShellApp {
            aumid: target.into(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn folder(id: &str, items: Vec<AppItem>) -> Slot {
    Slot::Folder(FolderItem {
        id: id.into(),
        name: "设计工具".into(),
        size: FolderSize::Compact,
        items,
    })
}

#[test]
fn folder_only_results_resolve_to_the_visible_alias_after_each_rename() {
    let mut board = Board::default();
    board.pages[0].slots = vec![
        folder("empty", vec![]),
        folder("one", vec![item("Brush", "paint"), item("View", "preview")]),
    ];
    board.pages.push(Page {
        id: "page-two".into(),
        slots: vec![
            Slot::App(item("Local", "paint")),
            Slot::App(item("Other", "other")),
            folder("two", vec![item("Draw", "paint"), item("Zoom", "scale")]),
        ],
    });
    let catalog = [item("Studio", "paint"), item("Unused", "extra")];
    let verify = |board: &Board, query: &str, expected: &[(&str, usize, usize, usize)]| {
        let results = search_apps(board, &catalog, query, usize::MAX);
        assert_eq!(results.len(), expected.len());
        for (hit, &(name, page, folder, item)) in results.iter().zip(expected) {
            let location = ItemLocation::FolderItem { page, folder, item };
            assert_eq!(hit.item.name, name);
            assert_eq!(hit.location, Some(location));
            assert_eq!(get_app(board, location), Some(&hit.item));
            assert_eq!(hit.folder_name.as_deref(), Some(query));
            assert_eq!(get_folder(board, page, folder).unwrap().name, query);
        }
        for limit in 0..=4 {
            assert_eq!(
                search_apps(board, &catalog, query, limit),
                results[..results.len().min(limit)]
            );
        }
    };
    verify(
        &board,
        "设计工具",
        &[("Brush", 0, 1, 0), ("View", 0, 1, 1), ("Zoom", 1, 2, 1)],
    );
    assert!(rename_folder(&mut board, 0, 1, "  绘图  "));
    verify(&board, "设计工具", &[("Draw", 1, 2, 0), ("Zoom", 1, 2, 1)]);
    verify(&board, "绘图", &[("Brush", 0, 1, 0), ("View", 0, 1, 1)]);
    assert!(rename_folder(&mut board, 1, 2, "缩放"));
    verify(&board, "设计工具", &[]);
    verify(&board, "缩放", &[("Draw", 1, 2, 0), ("Zoom", 1, 2, 1)]);
    verify(&board, "绘图", &[("Brush", 0, 1, 0), ("View", 0, 1, 1)]);
}
