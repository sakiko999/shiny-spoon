use deck_core::edit::{add_apps, add_empty_page, reflow_pages};
use deck_core::{AppItem, AppTarget, Board, Slot};

fn app(n: usize) -> AppItem {
    AppItem {
        id: "shared".into(),
        name: n.to_string(),
        target: AppTarget::ShellApp {
            aumid: n.to_string(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn order(board: &Board) -> Vec<usize> {
    board
        .pages
        .iter()
        .flat_map(|p| &p.slots)
        .map(|s| match s {
            Slot::App(a) => a.name.parse().unwrap(),
            _ => panic!("unexpected folder"),
        })
        .collect()
}

#[test]
fn multiple_dropped_files_are_not_reversed_on_the_next_page() {
    let mut board = Board::default();
    board.settings.cols = 4;
    board.settings.rows = 3;
    board.pages[0].slots = (0..12).map(|n| Slot::App(app(n))).collect();
    assert_eq!(add_apps(&mut board, 0, (12..17).map(app)), Some((1, 0)));
    assert_eq!(order(&board), (0..17).collect::<Vec<_>>());
}

#[test]
fn a_large_drop_preserves_every_alias_and_all_existing_page_neighbors() {
    for (columns, rows) in [(4, 3), (7, 5), (12, 8)] {
        let capacity = columns * rows;
        for occupied in [0, 1, capacity / 2, capacity - 1, capacity] {
            let mut board = Board::default();
            board.settings.cols = columns;
            board.settings.rows = rows;
            board.pages[0].slots = (0..occupied).map(|n| Slot::App(app(n))).collect();
            let next = add_empty_page(&mut board);
            board.pages[next].slots = (1000..1025).map(|n| Slot::App(app(n))).collect();
            reflow_pages(&mut board);
            let first = add_apps(&mut board, 0, (occupied..occupied + 257).map(app)).unwrap();
            assert_eq!(first, (occupied / capacity, occupied % capacity));
            assert_eq!(
                order(&board),
                (0..occupied + 257).chain(1000..1025).collect::<Vec<_>>()
            );
            assert!(board.pages.iter().all(|p| p.slots.len() <= capacity));
            let before = board.clone();
            reflow_pages(&mut board);
            assert_eq!(board, before);
        }
    }
}

#[test]
fn empty_stale_and_one_past_last_page_inputs_are_distinct() {
    let mut b = Board::default();
    let old = b.clone();
    assert_eq!(add_apps(&mut b, 1, []), None);
    assert_eq!(add_apps(&mut b, usize::MAX, [app(0)]), None);
    assert_eq!(b, old);
    assert_eq!(add_apps(&mut b, 1, [app(0)]), Some((1, 0)));
    assert_eq!(b.pages[0], old.pages[0]);
    assert_eq!(order(&b), [0]);
}
