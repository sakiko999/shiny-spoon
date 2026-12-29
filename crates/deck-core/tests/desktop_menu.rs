use deck_core::layout::{ListMove, ScreenLayout, ScreenLayoutOptions};

fn screen(w: f32, h: f32, ts: f32, bottom: f32) -> ScreenLayout {
    ScreenLayout::compute_with_options(
        w,
        h,
        ScreenLayoutOptions {
            text_scale: ts,
            bottom_inset: bottom,
            show_dock: false,
            ..Default::default()
        },
    )
}

#[test]
fn nine_folder_commands_cannot_extend_below_the_taskbar() {
    let l = screen(640., 460., 2.25, 110.);
    let menu = l.context_menu((630., 420.), 360., 9, 0);
    let height = menu.area.h;
    assert!(menu.page.count > 1);
    assert!(menu.footer.is_some());
    assert!(
        height + 24. <= l.screen_h - l.bottom_inset,
        "{height} high with {} available",
        l.screen_h - l.bottom_inset
    );
}

#[test]
fn every_visible_command_and_pager_fits_the_screen_without_moving_on_the_last_page() {
    for (w, h) in [(640., 460.), (853.3, 480.), (1280., 720.), (1920., 1080.)] {
        for scale in [1., 1.5, 2.25] {
            for inset in [0., 54., 120., 180.] {
                let l = screen(w, h, scale, inset);
                for origin in [(-20., -15.), (w + 20., h + 20.), (w * 0.5, h * 0.5)] {
                    for count in [1, 6, 7, 9, 25] {
                        let first = l.context_menu(origin, 2000., count, 0);
                        assert!(first.area.x >= 12. && first.area.y >= 12.);
                        assert!(first.area.right() <= w - 11.99);
                        assert!(first.area.bottom() <= h - l.bottom_inset - 11.99);
                        assert_eq!(first.footer.is_some(), first.page.count > 1);
                        let mut commands = Vec::new();
                        for p in 0..first.page.count {
                            let menu =
                                l.context_menu(origin, 2000., count, p * first.page.capacity);
                            assert_eq!(menu.area, first.area);
                            assert_eq!(menu.footer, first.footer);
                            let mut last = menu.area.y;
                            for i in menu.page.items.clone() {
                                let row = menu.row(i).unwrap();
                                assert!(
                                    row.y >= last - 0.01
                                        && row.bottom()
                                            <= menu.footer.map_or(menu.area.bottom(), |f| f.y)
                                                + 0.01
                                );
                                assert!(row.x >= menu.area.x && row.right() <= menu.area.right());
                                assert_eq!(row.h, l.drawer_metrics().menu_row_h);
                                commands.push(i);
                                last = row.bottom();
                            }
                            assert_eq!(menu.row(menu.page.items.end), None);
                            if menu.page.items.start > 0 {
                                assert_eq!(menu.row(0), None);
                            }
                        }
                        assert_eq!(commands, (0..count).collect::<Vec<_>>());
                    }
                }
            }
        }
    }
}

#[test]
fn navigation_uses_absolute_indices_and_saturates_on_empty_and_short_pages() {
    let l = screen(640., 460., 2.25, 120.);
    let menu = |n, i| l.context_menu((10., 10.), 180., n, i);
    let cap = menu(50, 0).page.capacity;
    assert!(cap >= 2);
    let n = cap * 2 + 1;
    assert_eq!(menu(0, 99).navigate(ListMove::First), None);
    assert_eq!(menu(n, 0).navigate(ListMove::Up), Some(0));
    assert_eq!(menu(n, cap - 1).navigate(ListMove::Down), Some(cap));
    assert_eq!(menu(n, cap + 1).navigate(ListMove::Right), Some(n - 1));
    assert_eq!(menu(n, n - 1).navigate(ListMove::Down), Some(n - 1));
    assert_eq!(menu(n, usize::MAX).navigate(ListMove::Left), Some(cap));
    assert_eq!(menu(n, 0).navigate(ListMove::Last), Some(n - 1));
    assert_eq!(menu(n, n - 1).navigate(ListMove::First), Some(0));
    assert_eq!(menu(n, 1).navigate(ListMove::Page(isize::MAX)), Some(n - 1));
    assert_eq!(menu(n, n - 1).navigate(ListMove::Page(isize::MIN)), Some(0));
}
