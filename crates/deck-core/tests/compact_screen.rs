use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};
use deck_core::{Rect, MAX_DOCK_ITEMS};

fn compact(width: f32, icons: usize, pages: usize) -> ScreenLayout {
    ScreenLayout::compute_with_options(
        width,
        540.,
        ScreenLayoutOptions {
            cols: 12,
            rows: 4,
            icon_size: 92.,
            text_scale: 2.25,
            dock_len: icons,
            page_count: pages,
            ..Default::default()
        },
    )
}
fn contains(outer: Rect, r: Rect) -> bool {
    r.x >= outer.x - 0.001
        && r.right() <= outer.right() + 0.001
        && r.y >= outer.y - 0.001
        && r.bottom() <= outer.bottom() + 0.001
}

#[test]
fn every_dock_pin_is_inside_its_capsule() {
    for width in [640., 720., 800., 960., 1024., 1280., 1920.] {
        for count in 1..=MAX_DOCK_ITEMS {
            let l = compact(width, count, 2);
            for i in 0..count {
                let r = l.dock_slot_rect(i);
                assert!(
                    contains(l.dock_pill, r),
                    "width={width} count={count} icon={i}: {r:?}"
                );
                assert!(r.w >= 28. && r.w == r.h);
            }
        }
    }
}

#[test]
fn dense_desktop_never_loses_the_outer_columns() {
    let l = compact(640., MAX_DOCK_ITEMS, 101);
    assert!(
        l.grid_bounds.x >= 0. && l.grid_bounds.right() <= 640.,
        "{:?}",
        l.grid_bounds
    );
    for col in 0..12 {
        let r = l.slot_icon_rect(col);
        assert!(r.x >= 0. && r.right() <= 640.);
    }
}

#[test]
fn thousands_of_pages_never_allocate_a_screen_wide_strip() {
    let l = compact(640., MAX_DOCK_ITEMS, 5000);
    assert!(
        l.dots_pill.x >= 0. && l.dots_pill.right() <= 640.,
        "{:?}",
        l.dots_pill
    );
}

#[test]
fn dock_pointer_padding_never_claims_a_neighbor() {
    for width in [640., 720., 960., 1280., 1920.] {
        for count in 1..=MAX_DOCK_ITEMS {
            let l = compact(width, count, 5);
            for i in 0..count {
                let r = l.dock_hit_rect(i);
                assert!(contains(l.dock_pill, r));
                assert!(contains(r, l.dock_slot_rect(i)));
                assert!(r.w >= 32.);
                if i > 0 {
                    assert!(l.dock_hit_rect(i - 1).right() <= r.x + 0.001);
                }
            }
        }
    }
}

#[test]
fn dot_window_tracks_both_ends_and_keeps_adjacent_pages_clickable() {
    for n in [2, 12, 21, 22, 5000, usize::MAX] {
        let l = compact(640., 16, n);
        for active in [0, 1, n / 2, n - 1, usize::MAX] {
            let selected = active.min(n - 1);
            let dots = l.visible_dots(active).collect::<Vec<_>>();
            assert!(dots.len() <= 21);
            assert!(dots.iter().any(|(i, _)| *i == selected));
            assert!(dots.iter().any(|(i, _)| *i == selected.saturating_sub(1)));
            assert!(dots.iter().any(|(i, _)| *i == (selected + 1).min(n - 1)));
            for &(i, r) in &dots {
                assert!(i < n && contains(l.dots_pill, r));
                assert!(r.w >= 16.);
            }
            for pair in dots.windows(2) {
                assert_eq!(pair[0].0 + 1, pair[1].0);
                assert!(pair[0].1.right() <= pair[1].1.x + 0.001);
            }
        }
    }
}
