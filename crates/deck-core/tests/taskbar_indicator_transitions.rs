use deck_core::taskbar::{merge_taskbar_entries, RunIndicator, RunningWindow};
use deck_core::{AppItem, AppTarget};

fn pin(name: &str) -> AppItem {
    AppItem {
        id: name.into(),
        name: name.into(),
        target: AppTarget::Executable {
            path: format!("C:/Apps/{name}.exe"),
            args: String::new(),
            workdir: String::new(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn window(hwnd: isize, title: &str) -> RunningWindow {
    RunningWindow {
        hwnd,
        title: title.into(),
        exe_path: r"C:\Apps\editor.exe".into(),
        aumid: None,
        is_active: false,
        is_minimized: false,
        is_flashing: false,
        monitor_idx: hwnd as usize % 2,
    }
}

#[test]
fn attention_wins_without_stealing_the_title_or_reordering_pins() {
    use RunIndicator::{Active, Flashing, Running, RunningMulti};
    let pins = [pin("Browser"), pin("Editor"), pin("Chat")];
    let check =
        |windows: &[RunningWindow], indicator, front, title: &str, subtitle: Option<&str>| {
            let entries = merge_taskbar_entries(&pins, windows, &[]);
            assert_eq!(entries.len(), pins.len());
            for (idx, pin) in pins.iter().enumerate() {
                let entry = &entries[idx];
                assert_eq!(entry.key, pin.id);
                assert_eq!(entry.pin_index, Some(idx));
                assert!(entry.is_pinned);
                if idx != 1 {
                    assert_eq!(entry.indicator(), RunIndicator::None);
                    assert_eq!(entry.primary_hwnd(), None);
                }
            }
            let editor = &entries[1];
            assert_eq!(editor.windows.len(), windows.len());
            assert_eq!(editor.indicator(), indicator);
            assert_eq!(editor.primary_hwnd(), front);
            assert_eq!(editor.tooltip_title(), title);
            assert_eq!(editor.tooltip_subtitle().as_deref(), subtitle);
        };
    let mut first = window(1, "  报告  ");
    let mut second = window(2, "Agenda");
    let group = Some("Editor — 2 windows");
    check(&[], RunIndicator::None, None, "Editor", None);
    first.is_active = true;
    check(
        std::slice::from_ref(&first),
        Active,
        Some(1),
        "报告",
        Some("Editor"),
    );
    first.is_active = false;
    first.is_minimized = true;
    check(
        std::slice::from_ref(&first),
        Running,
        Some(1),
        "报告",
        Some("Editor"),
    );
    check(
        &[first.clone(), second.clone()],
        RunningMulti,
        Some(2),
        "Agenda",
        group,
    );
    first.is_flashing = true;
    second.is_active = true;
    check(
        &[first.clone(), second.clone()],
        Flashing,
        Some(2),
        "Agenda",
        group,
    );
    first.is_flashing = false;
    check(
        &[first.clone(), second.clone()],
        Active,
        Some(2),
        "Agenda",
        group,
    );
    second.is_active = false;
    second.is_minimized = true;
    check(&[first, second], RunningMulti, Some(1), "报告", group);
    check(&[], RunIndicator::None, None, "Editor", None);
    let third = window(3, "  ");
    check(
        std::slice::from_ref(&third),
        Running,
        Some(3),
        "Editor",
        None,
    );
    check(
        &[third, window(4, "editor")],
        RunningMulti,
        Some(3),
        "Editor",
        group,
    );
    check(&[window(4, "editor")], Running, Some(4), "editor", None);
}

#[test]
fn unpinned_returning_group_has_only_current_handles_and_follows_survivors() {
    let pins = [pin("Mail"), pin("Photos")];
    let mut viewer = window(11, "Slides");
    viewer.exe_path = "D:/Viewer.exe".into();
    let first = merge_taskbar_entries(&pins, &[window(9, "Old"), viewer.clone()], &[]);
    let old = first[2].key.clone();
    let previous = first[2..].iter().map(|e| e.key.clone()).collect::<Vec<_>>();
    let after_close = merge_taskbar_entries(&pins, std::slice::from_ref(&viewer), &previous);
    assert_eq!(after_close.len(), 3);
    assert_eq!(after_close[2].primary_hwnd(), Some(11));
    let mut active = window(13, "Current");
    active.is_active = true;
    let reopened = merge_taskbar_entries(
        &pins,
        &[window(12, "Second"), active, viewer],
        std::slice::from_ref(&after_close[2].key),
    );
    assert_eq!(reopened.len(), 4);
    assert_eq!(reopened[0].key, "Mail");
    assert_eq!(reopened[1].key, "Photos");
    assert_eq!(reopened[2].primary_hwnd(), Some(11));
    let editor = &reopened[3];
    assert_eq!(editor.key, old);
    assert_eq!(editor.primary_hwnd(), Some(13));
    assert_eq!(editor.indicator(), RunIndicator::Active);
    assert_eq!(editor.tooltip_title(), "Current");
    assert_eq!(
        editor.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>(),
        [13, 12]
    );
}
