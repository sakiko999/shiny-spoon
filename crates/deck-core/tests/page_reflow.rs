use deck_core::edit::{merge_into_folder, move_slot, set_folder_size};
use deck_core::layout::pack_page_slots;
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Page, Slot};

fn app(id: usize) -> AppItem {
    AppItem {
        id: id.to_string(),
        name: format!("App {id}"),
        target: AppTarget::ShellApp {
            aumid: id.to_string(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn card(id: usize, size: FolderSize) -> Slot {
    Slot::Folder(FolderItem {
        id: format!("folder-{id}"),
        name: "Group".into(),
        size,
        items: vec![app(id)],
    })
}

fn full_pages(count: usize) -> Board {
    let mut b = Board::default();
    b.settings.cols = 4;
    b.settings.rows = 3;
    b.pages = (0..count)
        .map(|p| Page {
            id: format!("page-{p}"),
            slots: (p * 12..p * 12 + 12).map(|id| Slot::App(app(id))).collect(),
        })
        .collect();
    b
}

fn order(b: &Board) -> Vec<String> {
    b.pages
        .iter()
        .flat_map(|p| &p.slots)
        .map(|s| s.id().to_string())
        .collect()
}

fn check_bounds(b: &Board) {
    let (w, h) = (b.settings.cols, b.settings.rows);
    for page in &b.pages {
        let placements = pack_page_slots(&page.slots, w, h);
        assert_eq!(placements.len(), page.slots.len());
        for p in placements {
            assert!(
                p.row + p.span_h <= h,
                "{} exceeds row limit in {:?}",
                page.id,
                p
            );
            assert!(p.col + p.span_w <= w);
        }
    }
}

#[test]
fn enlarging_one_card_carries_multiple_slots_across_full_pages() {
    let mut b = full_pages(4);
    b.pages[0].slots[0] = card(0, FolderSize::Compact);
    let before = order(&b);
    assert!(set_folder_size(&mut b, 0, 0, FolderSize::Large));
    check_bounds(&b);
    assert_eq!(order(&b), before);
    assert_eq!(b.pages[0].slots.len(), 5);
    assert_eq!(b.pages[4].slots.len(), 7);
}

#[test]
fn merging_from_dock_keeps_later_slots_in_grid_and_order() {
    let mut b = full_pages(3);
    b.dock.push(app(36));
    let before = order(&b);
    let at = merge_into_folder(&mut b, ItemLocation::Dock { index: 0 }, 0, 0, "pair").unwrap();
    check_bounds(&b);
    assert_eq!(at, (0, 0));
    assert_eq!(order(&b)[1..], before[1..]);
}

#[test]
fn inserting_a_large_card_at_the_front_shifts_a_whole_suffix() {
    let mut b = full_pages(2);
    b.pages.push(Page {
        id: "tail".into(),
        slots: vec![card(24, FolderSize::Large)],
    });
    let mut before = order(&b);
    before.rotate_right(1);
    assert!(move_slot(&mut b, 2, 0, 0, 0));
    check_bounds(&b);
    assert_eq!(order(&b), before);
}

#[test]
fn every_supported_grid_handles_fragmentation_without_reordering_or_loss() {
    use deck_core::edit::reflow_pages;
    let mut initial = Board::default();
    for i in 0..257 {
        initial.pages[0].slots.push(if i % 3 == 0 {
            Slot::App(app(i))
        } else {
            card(i, FolderSize::ALL[(i * 13) % FolderSize::ALL.len()])
        });
    }
    let expected = order(&initial);
    for cols in 4..=12 {
        for rows in 3..=8 {
            let mut board = initial.clone();
            board.settings.cols = cols;
            board.settings.rows = rows;
            reflow_pages(&mut board);
            assert_eq!(order(&board), expected);
            check_bounds(&board);
            let once = board.clone();
            reflow_pages(&mut board);
            assert_eq!(once, board);
        }
    }
}

#[test]
fn already_valid_manual_page_breaks_and_empty_pages_survive() {
    let mut board = full_pages(2);
    board.pages[0].slots.truncate(3);
    board.pages.insert(1, Page::new("keep-blank"));
    let original = board.clone();
    deck_core::edit::reflow_pages(&mut board);
    assert_eq!(board, original);
}
