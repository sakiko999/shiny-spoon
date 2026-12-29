use deck_core::edit::{get_folder, reflow_pages, resize_folder};
use deck_core::layout::pack_page_slots;
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, Slot};

fn app(n: usize) -> AppItem {
    AppItem {
        id: "reused".into(),
        name: format!("入口 {n}"),
        target: AppTarget::ShellApp {
            aumid: format!("Suite.{}", n % 17),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn all_items(b: &Board) -> Vec<&AppItem> {
    b.pages
        .iter()
        .flat_map(|page| &page.slots)
        .flat_map(|slot| match slot {
            Slot::App(a) => std::slice::from_ref(a),
            Slot::Folder(f) => &f.items,
        })
        .collect()
}

#[test]
fn repeated_resizes_preserve_order_targets_and_page_capacity_even_with_duplicate_ids() {
    for (cols, rows) in [(4, 3), (5, 4), (8, 4), (12, 8)] {
        let capacity = cols * rows;
        for index in [0, capacity - 1, capacity, 2 * capacity - 1] {
            let mut b = Board::default();
            b.settings.cols = cols;
            b.settings.rows = rows;
            b.pages[0].slots = (0..capacity * 3).map(|n| Slot::App(app(n))).collect();
            let children: Vec<_> = (400..431).map(app).collect();
            b.pages[0].slots[index] = Slot::Folder(FolderItem {
                id: "reused".into(),
                name: "常用".into(),
                size: FolderSize::Compact,
                items: children.clone(),
            });
            reflow_pages(&mut b);
            let original = b.clone();
            let mut loc = (index / capacity, index % capacity);
            for round in 0..3 {
                for size in FolderSize::ALL.into_iter().cycle().skip(1).take(5) {
                    loc = resize_folder(&mut b, loc.0, loc.1, size).expect("card disappeared");
                    let card = get_folder(&b, loc.0, loc.1).unwrap();
                    assert_eq!(card.size, size);
                    assert_eq!(card.items, children);
                    assert_eq!(
                        all_items(&b),
                        all_items(&original),
                        "{cols}x{rows} index {index} round {round}"
                    );
                    for page in &b.pages {
                        let packed = pack_page_slots(&page.slots, cols, rows);
                        assert_eq!(packed.len(), page.slots.len());
                        assert!(packed
                            .iter()
                            .all(|r| r.col + r.span_w <= cols && r.row + r.span_h <= rows));
                    }
                    let bytes = serde_json::to_vec(&b).unwrap();
                    b = serde_json::from_slice(&bytes).unwrap();
                    reflow_pages(&mut b);
                    assert_eq!(serde_json::to_vec(&b).unwrap(), bytes);
                }
            }
        }
    }
}
