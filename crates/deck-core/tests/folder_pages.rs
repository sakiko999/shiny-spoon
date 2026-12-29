use deck_core::layout::{resolve_drag_intent, DragIntent, ScreenLayout, ScreenLayoutOptions};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot};

fn screen(w: f32, h: f32, ts: f32) -> ScreenLayout {
    ScreenLayout::compute_with_options(
        w,
        h,
        ScreenLayoutOptions {
            text_scale: ts,
            bottom_inset: 100.,
            show_dock: false,
            ..Default::default()
        },
    )
}

fn board(count: usize) -> Board {
    let mut b = Board::default();
    b.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "folder".into(),
        name: "Apps".into(),
        size: FolderSize::Wide,
        items: (0..count)
            .map(|i| AppItem {
                id: i.to_string(),
                name: i.to_string(),
                target: AppTarget::ShellApp {
                    aumid: i.to_string(),
                },
                icon_path: None,
                accent_hex: None,
            })
            .collect(),
    }));
    b
}

#[test]
fn last_item_of_a_large_folder_is_inside_the_modal() {
    let layout = screen(1920., 1080., 1.);
    let modal = layout.folder_modal_rect(67);
    let tile = layout.folder_item_rect(modal, 66, 67);
    assert!(tile.bottom() <= modal.bottom());
}

#[test]
fn reordering_on_a_later_sheet_does_not_move_a_first_sheet_item() {
    let layout = screen(1920., 1080., 1.);
    let modal = layout.folder_modal_rect(67);
    let target = layout.folder_item_rect(modal, 1, 67);
    let from = ItemLocation::FolderItem {
        page: 0,
        folder: 0,
        item: 24,
    };
    assert_eq!(
        resolve_drag_intent(
            &layout,
            &board(67),
            false,
            Some(from),
            Some((0, 0)),
            0,
            (target.cx(), target.cy())
        ),
        DragIntent::ReorderInFolder { index: 21 }
    );
}

#[test]
fn each_folder_item_has_one_nonoverlapping_hit_rect_at_all_scales() {
    for (w, h) in [(640., 460.), (768., 540.), (1280., 720.), (1920., 1080.)] {
        for text in [1., 1.5, 2.25] {
            let layout = screen(w, h, text);
            for len in [0, 1, 3, 8, 9, 10, 16, 17, 20, 21, 99, 503] {
                let modal = layout.folder_modal_rect(len);
                assert!(modal.y >= layout.top_bar.bottom());
                assert!(modal.bottom() <= h - layout.bottom_inset);
                let first = layout.folder_page(len, 0);
                let last = layout.folder_page(len, usize::MAX);
                assert_eq!(first.step(-1), 0);
                assert_eq!(last.index, first.count - 1);
                assert_eq!(last.step(1), last.index);
                let mut seen = Vec::new();
                for p in 0..first.count {
                    let page = layout.folder_page(len, p);
                    assert!(page.items.len() <= 20);
                    for i in page.items.clone() {
                        let tile = layout.folder_item_rect(modal, i, len);
                        assert!(tile.x >= modal.x && tile.right() <= modal.right());
                        assert!(tile.y >= layout.folder_title_rect(modal).bottom());
                        assert!(tile.bottom() <= modal.bottom());
                        assert!(tile.h >= layout.icon_size + layout.tile_label_h + 10.);
                        for j in page.items.start..i {
                            let prev = layout.folder_item_rect(modal, j, len);
                            assert!(prev.right() <= tile.x || prev.bottom() <= tile.y);
                        }
                        seen.push(i);
                    }
                }
                assert_eq!(seen, (0..len).collect::<Vec<_>>());
            }
        }
    }
}

#[test]
fn partial_last_page_drag_clamps_to_real_items() {
    let layout = screen(1920., 1080., 1.);
    let modal = layout.folder_modal_rect(21);
    let from = ItemLocation::FolderItem {
        page: 0,
        folder: 0,
        item: 20,
    };
    assert_eq!(
        resolve_drag_intent(
            &layout,
            &board(21),
            false,
            Some(from),
            Some((0, 0)),
            0,
            (modal.right() - 5., modal.bottom() - 5.)
        ),
        DragIntent::ReorderInFolder { index: 20 }
    );
}
