use deck_core::edit::{get_folder, insert_into_folder};
use deck_core::store::{load_board, save_board};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot};
use std::fs;

fn layout() -> Board {
    let mut board = Board::default();
    for f in 0..3 {
        let items = (0..4)
            .map(|i| AppItem {
                id: format!("{f}-{i}"),
                name: format!("Tool {f}-{i}"),
                target: AppTarget::Executable {
                    path: format!("{f}-{i}.exe"),
                    args: String::new(),
                    workdir: String::new(),
                },
                icon_path: None,
                accent_hex: None,
            })
            .collect();
        board.pages[0].slots.push(Slot::Folder(FolderItem {
            id: format!("folder-{f}"),
            name: format!("Group {f}"),
            size: FolderSize::Medium,
            items,
        }));
    }
    board
}

fn ids(board: &Board) -> Vec<String> {
    let mut result: Vec<_> = (0..3)
        .flat_map(|i| &get_folder(board, 0, i).unwrap().items)
        .map(|item| item.id.clone())
        .collect();
    result.sort();
    result
}

#[test]
fn generated_cross_folder_moves_conserve_apps_across_reloads() {
    let path = std::env::temp_dir().join(format!("deck-sequences-{}.json", std::process::id()));
    let expected = ids(&layout());
    for seed in 1..=16u32 {
        let mut board = layout();
        let mut state = seed;
        for step in 0..64 {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = state as usize;
            // Keep at least two items per folder. Dissolution is a separate scenario.
            let src = (0..3)
                .map(|i| (n % 3 + i) % 3)
                .find(|i| get_folder(&board, 0, *i).unwrap().items.len() > 2)
                .unwrap();
            let dst = (src + 1 + ((n >> 8) % 2)) % 3;
            let items = &get_folder(&board, 0, src).unwrap().items;
            let item = (n >> 12) % items.len();
            let moved = items[item].id.clone();
            let from = ItemLocation::FolderItem {
                page: 0,
                folder: src,
                item,
            };
            assert_eq!(
                insert_into_folder(&mut board, from, 0, dst),
                Some((0, dst)),
                "seed {seed}, step {step}"
            );
            assert!(
                get_folder(&board, 0, dst)
                    .unwrap()
                    .items
                    .iter()
                    .any(|app| app.id == moved),
                "seed {seed}, step {step}"
            );
            assert_eq!(ids(&board), expected, "seed {seed}, step {step}");
            if step % 16 == 15 {
                save_board(&path, &board).unwrap();
                let restored = load_board(&path).unwrap();
                assert_eq!(restored, board, "seed {seed}, step {step}");
                board = restored;
            }
        }
    }
    fs::remove_file(path).unwrap();
}
