use deck_core::layout::{ScreenLayout, ScreenLayoutOptions};
use deck_core::taskbar::{
    compute_taskbar_layout, compute_taskbar_layout_with_spacing, hit_test_taskbar,
    merge_taskbar_entries, ClockMetrics, RunningWindow,
};

#[test]
fn spacing_respects_toolbar_dock_and_island_hit_regions_at_all_scales() {
    let windows = (1..=48)
        .map(|hwnd| RunningWindow {
            hwnd,
            title: format!("Window {hwnd}"),
            exe_path: format!(r"C:\Apps\{hwnd}.exe"),
            aumid: None,
            is_active: false,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        })
        .collect::<Vec<_>>();
    let apps = merge_taskbar_entries(&[], &windows, &[]);
    for (width, height) in [
        (640., 460.),
        (853.33, 480.),
        (960., 540.),
        (1366., 768.),
        (1920., 1080.),
        (3840., 2160.),
    ] {
        for scale in [1., 1.25, 1.75, 2., 2.25] {
            let c = ClockMetrics::estimated(scale, 12, 8);
            let plain = compute_taskbar_layout(width, height, scale, &apps, c);
            for spacing in [80, 95, 100, 115, 125] {
                let bar =
                    compute_taskbar_layout_with_spacing(width, height, scale, &apps, c, spacing);
                assert!(bar.main_island.right() <= bar.right_island.x);
                assert!(bar.clock_time_rect.right() <= bar.clock_btn.right());
                assert!(bar.clock_time_rect.w + 0.001 >= c.time_w);
                assert!(bar.clock_date_rect.w == 0. || bar.clock_date_rect.w >= c.date_w);
                if width >= 1366. {
                    assert!(bar.clock_date_rect.w >= c.date_w);
                }
                if width == 640. && scale == 2.25 {
                    assert_eq!(bar.clock_date_rect.w, 0.);
                }
                assert!(bar.show_desktop_btn.right() <= bar.right_island.right());
                for r in bar.app_slots.iter().copied().chain(bar.overflow_btn) {
                    assert!(r.w >= 38. && r.right() <= bar.main_island.right());
                    assert!(hit_test_taskbar(&bar, &apps, (r.cx(), r.cy())).is_some());
                }
                if spacing == 100 {
                    assert_eq!(bar.app_slots, plain.app_slots);
                }
                if spacing > 100 {
                    assert!(bar.app_slots[0].w > plain.app_slots[0].w);
                }
                for dock in [true, false] {
                    let opts = ScreenLayoutOptions {
                        rows: 8,
                        cols: 12,
                        icon_size: 92.,
                        text_scale: scale,
                        show_dock: dock,
                        dock_len: 16,
                        bottom_inset: 110.,
                        page_count: 16,
                        ..Default::default()
                    };
                    let l = ScreenLayout::compute_with_spacing(width, height, opts, spacing);
                    assert!(l.search_pill.right() < l.edit_btn.x);
                    assert!(l.settings_btn.right() < l.close_btn.x);
                    assert!(l.grid_bounds.y >= l.top_bar.bottom());
                    assert!(l.grid_bounds.bottom() <= l.dots_pill.y + 0.001);
                    if dock {
                        let mut right = l.dock_pill.x;
                        for i in 0..16 {
                            let hit = l.dock_hit_rect(i);
                            assert!(right <= hit.x && hit.right() <= l.dock_pill.right());
                            right = hit.right();
                        }
                    }
                }
            }
        }
    }
}
