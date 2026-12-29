use deck_core::taskbar::{
    build_item_context_menu, compute_taskbar_layout, merge_taskbar_entries, ClockMetrics,
    RunningWindow, TaskbarMenuCmd,
};

#[test]
fn every_window_in_a_large_group_has_a_focus_command() {
    let windows: Vec<_> = (1..=41)
        .map(|hwnd| RunningWindow {
            hwnd,
            title: format!("Document {hwnd}"),
            exe_path: r"C:\Tools\Editor.exe".into(),
            aumid: None,
            is_active: hwnd == 30,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        })
        .collect();
    let entries = merge_taskbar_entries(&[], &windows, &[]);
    assert_eq!(entries.len(), 1);
    let menu = build_item_context_menu(&entries[0]);
    let mut commands: Vec<_> = menu
        .iter()
        .filter_map(|item| match item.cmd {
            TaskbarMenuCmd::FocusWindow(hwnd) => Some(hwnd),
            _ => None,
        })
        .collect();
    commands.sort_unstable();
    assert_eq!(commands, (1..=41).collect::<Vec<_>>());
    assert_eq!(menu.iter().filter(|item| item.active_mark).count(), 1);
}

use deck_core::taskbar::{TaskbarList, TaskbarListKind, TASKBAR_OUTER_MARGIN};

#[test]
fn menu_and_overflow_reach_every_row_with_large_fonts_and_extreme_anchors() {
    for (w, h) in [
        (640., 460.),
        (800., 600.),
        (1280., 720.),
        (1920., 1080.),
        (3840., 2160.),
    ] {
        for scale in [1., 1.5, 2.25] {
            let layout =
                compute_taskbar_layout(w, h, scale, &[], ClockMetrics::estimated(scale, 10, 8));
            for kind in [
                TaskbarListKind::Menu { label_width: 800. },
                TaskbarListKind::Overflow,
            ] {
                for anchor in [-100., w / 2., w + 100.] {
                    for len in [0, 1, 6, 9, 10, 11, 31, 199] {
                        let mut seen = Vec::new();
                        let mut requested = 0;
                        loop {
                            let view =
                                TaskbarList::new(&layout, anchor, len, scale, kind, requested);
                            let area = view.area;
                            assert!(
                                area.x >= TASKBAR_OUTER_MARGIN
                                    && area.right() <= w - TASKBAR_OUTER_MARGIN
                            );
                            assert!(
                                area.y >= TASKBAR_OUTER_MARGIN
                                    && area.bottom() <= layout.main_island.y - 10.
                            );
                            assert_eq!(view.page.index, requested);
                            assert_eq!(view.footer.is_some(), view.page.count > 1);
                            assert_eq!(view.hit(area.cx(), area.y + 1.), None);
                            assert_eq!(view.hit(area.x + 1., area.cy()), None);
                            if let Some(f) = view.footer {
                                assert_eq!(view.hit(f.cx(), f.cy()), None);
                                assert!(f.bottom() <= area.bottom());
                                assert!(f.h >= 32.);
                            }
                            for index in view.page.items.clone() {
                                let row = view.row(index).unwrap();
                                assert_eq!(view.hit(row.cx(), row.cy()), Some(index));
                                assert!(row.y >= area.y);
                                assert!(row.bottom() <= view.footer.map_or(area.bottom(), |f| f.y));
                                seen.push(index);
                            }
                            assert!(view.row(view.page.items.end).is_none());
                            let next = view.page.step(1);
                            if next == requested {
                                break;
                            }
                            requested = next;
                        }
                        assert_eq!(seen, (0..len).collect::<Vec<_>>());
                    }
                }
            }
        }
    }
}

#[test]
fn last_page_clamps_after_windows_close_and_footer_cannot_activate_a_row() {
    let bar = compute_taskbar_layout(640., 460., 2.25, &[], ClockMetrics::estimated(2.25, 10, 8));
    let view = |n, i| TaskbarList::new(&bar, 320., n, 2.25, TaskbarListKind::Overflow, i);
    let last = view(99, usize::MAX);
    assert!(last.page.index > 0);
    let footer = last.footer.unwrap();
    assert_eq!(last.hit(footer.cx(), footer.y), None);
    let after = view(1, last.page.index);
    assert_eq!(after.page.items, 0..1);
    assert_eq!(after.page.index, 0);
    assert!(after.footer.is_none());
    assert!(view(0, 0).row(0).is_none());
}
