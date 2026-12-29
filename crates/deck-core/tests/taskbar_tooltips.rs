use deck_core::rect;
use deck_core::taskbar::{
    compute_taskbar_layout, hit_test_taskbar, merge_taskbar_entries, tooltip_rect, ClockMetrics,
    RunningWindow, TASKBAR_OUTER_MARGIN,
};

#[test]
fn tooltips_clear_the_bar_and_do_not_change_button_or_icon_hits() {
    let running: Vec<_> = (1..=30)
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
        .collect();
    let entries = merge_taskbar_entries(&[], &running, &[]);
    let mut visited = 0;
    for (width, height) in [
        (640., 460.),
        (853.333, 480.),
        (1366., 768.),
        (3440., 1440.),
        (5120., 1440.),
    ] {
        for scale in [1., 1.25, 1.5, 1.75, 2., 2.25] {
            let clock = ClockMetrics::estimated(scale, 12, 8);
            let layout = compute_taskbar_layout(width, height, scale, &entries, clock);
            let anchors = [layout.home_btn, layout.clock_btn, layout.show_desktop_btn]
                .into_iter()
                .chain(layout.app_slots.iter().copied())
                .chain(layout.overflow_btn);
            for anchor in anchors {
                let center = (anchor.cx(), anchor.cy());
                let target = hit_test_taskbar(&layout, &entries, center)
                    .expect("anchor must be interactive");
                for (w, h) in [(1., 1.), (80., 36.), (241.5, 59.75), (width * 3., 400.)] {
                    let normal = tooltip_rect(&layout, anchor, w, h, false);
                    let magnified = tooltip_rect(&layout, anchor, w, h, true);
                    assert_eq!(
                        (normal.x, normal.w, normal.h),
                        (magnified.x, magnified.w, magnified.h)
                    );
                    assert!(magnified.y < normal.y);
                    for tip in [normal, magnified] {
                        assert!(
                            tip.x >= 0. && tip.right() <= width,
                            "{width} {scale} {tip:?}"
                        );
                        assert!(
                            tip.y >= 0.
                                && tip.bottom() < layout.main_island.y.min(layout.right_island.y)
                        );
                        assert!(
                            tip.x <= anchor.cx() && anchor.cx() <= tip.right(),
                            "{anchor:?} -> {tip:?}"
                        );
                        assert!(hit_test_taskbar(&layout, &entries, (tip.cx(), tip.cy())).is_none());
                        assert_eq!(
                            hit_test_taskbar(&layout, &entries, center).as_ref(),
                            Some(&target)
                        );
                    }
                    visited += 1;
                }
            }
            // A pointer right against either monitor edge still gets a visible bubble.
            for x in [0., width - 1.] {
                let tip = tooltip_rect(
                    &layout,
                    rect(x, layout.main_island.y, 1., 1.),
                    width * 2.,
                    60.,
                    true,
                );
                assert_eq!(tip.x, TASKBAR_OUTER_MARGIN);
                assert!(tip.right() <= width);
            }
        }
    }
    assert!(visited > 1000);
}
