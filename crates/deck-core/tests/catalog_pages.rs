use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};
fn layout(w: f32, h: f32, text: f32, inset: f32) -> ScreenLayout {
    ScreenLayout::compute_with_options(
        w,
        h,
        ScreenLayoutOptions {
            text_scale: text,
            bottom_inset: inset,
            show_dock: false,
            ..Default::default()
        },
    )
}

#[test]
fn catalog_first_row_is_fully_visible_on_a_compact_display() {
    let l = layout(640., 460., 2.25, 145.);
    let tools = l.catalog_page(150, 0);
    assert!(tools.tools().is_some());
    let page = l.catalog_page(150, tools.page.step(1));
    let bottom = page.app_row(0).unwrap().bottom();
    assert!(bottom <= page.footer.y);
    assert!(
        bottom <= l.drawer_rect.h - 12.,
        "row bottom {bottom} drawer height {}",
        l.drawer_rect.h
    );
}

#[test]
fn all_buttons_and_each_catalog_row_are_accessible_exactly_once() {
    for (w, h) in [
        (640., 460.),
        (853.3, 480.),
        (1024., 768.),
        (1920., 1080.),
        (3840., 2160.),
    ] {
        for ts in [1., 1.25, 1.5, 2.25] {
            for inset in [0., 80., 145.] {
                let l = layout(w, h, ts, inset);
                let dm = l.drawer_metrics();
                for count in [0, 1, 2, 7, 50, 301] {
                    let first = l.catalog_page(count, 0);
                    assert!(first.page.capacity >= 2);
                    let mut seen = Vec::new();
                    let mut requested = 0;
                    for page in 0..first.page.count {
                        let visible = l.catalog_page(count, requested);
                        assert_eq!(visible.page.index, page);
                        assert_eq!(visible.footer, first.footer);
                        assert_eq!(visible.tools().is_some(), page == 0);
                        assert!(visible.footer.bottom() <= l.drawer_rect.h - 12.);
                        let mut bottom = dm.body_top;
                        if let Some([tl, tr, bl, br]) = visible.tools() {
                            assert!(tl.right() < tr.x && bl.right() < br.x);
                            assert!(tl.bottom() < bl.y && tr.bottom() < br.y);
                            assert!(tl.y >= dm.body_top && br.right() <= l.drawer_rect.w);
                            assert!(tl.h >= dm.btn_h);
                            bottom = br.bottom();
                        }
                        for idx in visible.apps() {
                            let row = visible.app_row(idx).unwrap();
                            assert!(
                                row.y >= bottom && row.h >= l.typo.drawer_row_title_size * 1.15
                            );
                            assert!(row.x > 0. && row.right() < l.drawer_rect.w);
                            bottom = row.bottom();
                            seen.push(idx);
                        }
                        assert!(bottom < visible.footer.y);
                        assert!(visible.app_row(visible.apps().end).is_none());
                        assert!(visible.app_row(usize::MAX).is_none());
                        requested = visible.page.step(1);
                    }
                    assert_eq!(seen, (0..count).collect::<Vec<_>>());
                    let tail = l.catalog_page(count, usize::MAX);
                    assert_eq!(tail.page.index, requested);
                    assert_eq!(tail.page.step(isize::MIN), 0);
                }
            }
        }
    }
}
