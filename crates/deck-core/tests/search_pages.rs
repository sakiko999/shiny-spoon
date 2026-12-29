use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};

fn compact() -> ScreenLayout {
    ScreenLayout::compute_with_options(
        640.,
        460.,
        ScreenLayoutOptions {
            bottom_inset: 115.,
            icon_size: 88.,
            text_scale: 2.25,
            ..Default::default()
        },
    )
}

#[test]
fn result_twenty_four_stays_above_the_dock_on_compact_displays() {
    let l = compact();
    let last = l.search_tile_rect(23);
    assert!(last.bottom() <= l.search_grid_bounds.bottom(), "{last:?}");
}

use deck_core::layout::SearchMove;

#[test]
fn visible_results_fit_without_overlap_and_keep_absolute_indices() {
    for (w, h) in [
        (640., 460.),
        (960., 540.),
        (1024., 768.),
        (1280., 720.),
        (1920., 1080.),
        (2560., 1440.),
    ] {
        for text_scale in [1., 1.5, 2.25] {
            for show_dock in [true, false] {
                for icon_size in [32., 56., 88.] {
                    let l = ScreenLayout::compute_with_options(
                        w,
                        h,
                        ScreenLayoutOptions {
                            text_scale,
                            show_dock,
                            icon_size,
                            bottom_inset: 115.,
                            ..Default::default()
                        },
                    );
                    let grid = l.search_grid_bounds;
                    let footer = l.search_footer_rect();
                    assert!(footer.bottom() <= l.dock_pill.y);
                    let mut shown = Vec::new();
                    while shown.len() < 24 {
                        let page = l.search_page(24, shown.len());
                        assert_eq!(page.items.start, shown.len());
                        for i in page.items.clone() {
                            let r = l.search_tile_rect(i);
                            assert!(r.x >= grid.x && r.right() <= grid.right() + 0.01);
                            assert!(r.y >= grid.y && r.bottom() <= footer.y);
                            assert_eq!(l.search_page(24, i), page);
                            assert_eq!(l.search_hit(24, page.items.start, r.cx(), r.cy()), Some(i));
                            for j in page.items.start..i {
                                let earlier = l.search_tile_rect(j);
                                assert!(earlier.right() <= r.x || earlier.bottom() <= r.y);
                            }
                            shown.push(i);
                        }
                    }
                    assert_eq!(shown, (0..24).collect::<Vec<_>>());
                    assert_eq!(l.search_hit(24, 0, footer.cx(), footer.cy()), None);
                }
            }
        }
    }
}

#[test]
fn short_tail_and_empty_results_have_no_phantom_targets() {
    use SearchMove::*;
    let l = compact();
    let cap = l.search_page(24, 0).capacity;
    assert!((2..24).contains(&cap));
    assert_eq!(l.search_page(0, usize::MAX).items, 0..0);
    assert_eq!(l.search_move(0, usize::MAX, Last), None);
    let len = cap * 2 + 1;
    assert_eq!(l.search_move(len, usize::MAX, First), Some(0));
    assert_eq!(l.search_move(len, 3, Last), Some(len - 1));
    assert_eq!(l.search_move(len, 0, Left), Some(0));
    assert_eq!(l.search_move(len, cap - 1, Right), Some(cap));
    assert_eq!(l.search_move(len, cap - 1, Page(-1)), Some(cap - 1));
    assert_eq!(l.search_move(len, 1, Page(1)), Some(cap + 1));
    assert_eq!(l.search_move(len, cap + 1, Page(1)), Some(len - 1));
    assert_eq!(l.search_move(len, len - 1, Page(1)), Some(len - 1));
    assert_eq!(l.search_move(len, len - 1, Right), Some(len - 1));
    let gap = l.search_tile_rect(1);
    assert_eq!(l.search_hit(len, usize::MAX, gap.cx(), gap.cy()), None);
}

#[test]
fn vertical_navigation_follows_the_drawn_column_across_pages() {
    use SearchMove::*;
    for l in [
        compact(),
        ScreenLayout::compute(1920., 1080., 8, 4, 56., 0, 1),
    ] {
        let cap = l.search_page(100, 0).capacity;
        let len = cap * 2 + 1;
        let idx = cap + 1;
        let above = l.search_move(len, idx, Up).unwrap();
        assert!(above < cap);
        assert_eq!(l.search_tile_rect(above).cx(), l.search_tile_rect(idx).cx());
        assert_eq!(l.search_move(len, above, Down), Some(idx));
        assert_eq!(l.search_move(len, 1, Up), Some(1));
        assert_eq!(l.search_move(len, len - 2, Down), Some(len - 1));
        assert_eq!(l.search_move(len, len - 1, Down), Some(len - 1));
    }
}
