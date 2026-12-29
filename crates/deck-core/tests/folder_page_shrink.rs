use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};

#[test]
fn shrinking_a_folder_reclamps_the_old_page_and_keeps_each_survivor_reachable() {
    for (width, height) in [(640., 460.), (735., 569.), (1024., 768.), (1920., 1080.)] {
        for scale in [1., 1.5, 2.25] {
            let layout = ScreenLayout::compute_with_options(
                width,
                height,
                ScreenLayoutOptions {
                    text_scale: scale,
                    bottom_inset: 100.,
                    show_dock: false,
                    ..Default::default()
                },
            );
            let mut ids: Vec<_> = (0..97).map(|i| i * 31 % 97).collect();
            let mut old_last = layout.folder_page(ids.len(), usize::MAX).index;
            assert!(old_last > 0);
            let mut last_page_removed = false;
            loop {
                let len = ids.len();
                let visible = layout.folder_page(len, old_last);
                let last = layout.folder_page(len, usize::MAX);
                assert_eq!(visible.index, old_last.min(last.index));
                assert!(visible.items.end <= len);
                assert_eq!(visible.items.is_empty(), len == 0);
                if old_last > last.index {
                    last_page_removed = true;
                    assert_eq!(visible, last);
                }
                assert_eq!(last.items.end, len);
                assert_eq!(last.step(1), last.index);
                let modal = layout.folder_modal_rect(len);
                let mut seen = vec![];
                let mut index = visible.step(isize::MIN);
                assert_eq!(index, 0);
                for page_index in 0..visible.count {
                    let page = layout.folder_page(len, index);
                    assert_eq!(page.index, page_index);
                    assert_eq!(page.items.start, seen.len());
                    for item in page.items.clone() {
                        let tile = layout.folder_item_rect(modal, item, len);
                        assert!(tile.x >= modal.x && tile.right() <= modal.right());
                        assert!(tile.y >= layout.folder_title_rect(modal).bottom());
                        assert!(tile.bottom() <= modal.bottom());
                        seen.push(ids[item]);
                    }
                    index = page.step(1);
                }
                assert_eq!(seen, ids);
                if ids.is_empty() {
                    assert_eq!(visible.count, 1);
                    assert_eq!(visible.index, 0);
                    break;
                }
                assert_eq!(last.items.last(), Some(len - 1));
                old_last = last.index;
                ids.pop();
            }
            assert!(last_page_removed);
        }
    }
}
