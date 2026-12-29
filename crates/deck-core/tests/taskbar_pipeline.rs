use deck_core::taskbar::{
    compute_taskbar_layout, hit_test_taskbar, merge_taskbar_entries, ClockMetrics, RunIndicator,
    RunningWindow, TaskbarEntry, TaskbarHit,
};
use deck_core::{AppItem, AppTarget};

fn window(id: isize, exe: &str) -> RunningWindow {
    RunningWindow {
        hwnd: id,
        title: format!("Document {id}"),
        exe_path: format!(r"C:\Tools\{exe}.exe"),
        aumid: None,
        is_active: false,
        is_minimized: false,
        is_flashing: false,
        monitor_idx: 0,
    }
}

fn pin() -> AppItem {
    AppItem {
        id: "editor-pin".into(),
        name: "My editor".into(),
        target: AppTarget::Executable {
            path: "c:/tools/EDITOR.EXE".into(),
            args: String::new(),
            workdir: String::new(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn check_hits(entries: &[TaskbarEntry], width: f32, scale: f32) -> usize {
    let metrics = ClockMetrics::estimated(scale, 10, 8);
    let layout = compute_taskbar_layout(width, 768., scale, entries, metrics);
    let hit = |x, y| hit_test_taskbar(&layout, entries, (x, y));
    let center = layout.main_island.cy();
    let visible = layout.visible_app_count;
    assert_eq!(layout.app_slots.len(), visible);
    assert!(layout.main_island.right() < layout.right_island.x);
    for (index, slot) in layout.app_slots.iter().enumerate() {
        let expected = TaskbarHit::AppSlot {
            index,
            key: entries[index].key.clone(),
        };
        assert_eq!(hit(slot.cx(), slot.cy()), Some(expected.clone()));
        assert_eq!(hit(slot.cx(), layout.screen_h - 1.), Some(expected));
        assert_eq!(hit(slot.cx(), slot.y - 1.), None);
    }
    assert_eq!(
        hit(layout.home_btn.cx(), center),
        Some(TaskbarHit::HomeButton)
    );
    for x in [layout.home_divider_x, layout.pin_divider_x]
        .into_iter()
        .flatten()
    {
        assert_eq!(hit(x, center), Some(TaskbarHit::MainIslandChrome));
    }
    let gap = (layout.main_island.right() + layout.right_island.x) / 2.;
    assert_eq!(hit(gap, center), None);
    assert_eq!(hit(0., layout.screen_h - 1.), None);
    if visible < entries.len() {
        let overflow = layout.overflow_btn.expect("missing overflow control");
        assert_eq!(
            hit(overflow.cx(), overflow.cy()),
            Some(TaskbarHit::OverflowButton {
                hidden_count: entries.len() - visible
            })
        );
    } else {
        assert!(layout.overflow_btn.is_none());
    }
    visible
}

#[test]
fn pinned_app_and_running_group_survive_focus_changes_and_partial_closure() {
    let pin = [pin()];
    let mut windows = vec![
        window(11, "Editor"),
        window(12, "editor"),
        window(13, "viewer"),
        window(14, "client"),
    ];
    windows[1].is_active = true;
    let initial = merge_taskbar_entries(&pin, &windows, &[]);
    assert_eq!(initial.len(), 3);
    assert_eq!(initial[0].key, "editor-pin");
    assert_eq!(initial[0].windows.len(), 2);
    assert_eq!(initial[0].primary_hwnd(), Some(12));
    assert_eq!(initial[0].indicator(), RunIndicator::Active);
    assert_eq!(check_hits(&initial, 1280., 1.), 3);
    let order: Vec<_> = initial[1..].iter().map(|e| e.key.clone()).collect();

    windows.remove(1);
    windows.reverse();
    windows[0].is_active = true;
    let updated = merge_taskbar_entries(&pin, &windows, &order);
    assert_eq!(updated.len(), 3);
    assert_eq!(updated[0].primary_hwnd(), Some(11));
    assert_eq!(updated[0].indicator(), RunIndicator::Running);
    assert_eq!(updated[1].primary_hwnd(), Some(13));
    assert_eq!(updated[2].primary_hwnd(), Some(14));
    assert_eq!(updated[2].indicator(), RunIndicator::Active);
    assert_eq!(check_hits(&updated, 1280., 1.), 3);

    let closed = merge_taskbar_entries(&pin, &[], &order);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].key, "editor-pin");
    assert_eq!(closed[0].indicator(), RunIndicator::None);
    assert_eq!(check_hits(&closed, 640., 2.25), 1);
}

#[test]
fn overflow_recomputes_visible_targets_after_applications_close() {
    let windows: Vec<_> = (1..=24)
        .map(|id| window(id, &format!("tool{id}")))
        .collect();
    let entries = merge_taskbar_entries(&[pin()], &windows, &[]);
    assert_eq!(entries.len(), 25);
    let order: Vec<_> = entries[1..].iter().map(|e| e.key.clone()).collect();
    for scale in [1., 1.5, 2.25] {
        for width in [640., 800., 960., 1280.] {
            let visible = check_hits(&entries, width, scale);
            assert!((1..entries.len()).contains(&visible));
            let remaining = merge_taskbar_entries(&[pin()], &windows[23..], &order);
            assert_eq!(remaining.len(), 2);
            assert_eq!(remaining[1].primary_hwnd(), Some(24));
            assert_eq!(check_hits(&remaining, width, scale), 2);
        }
    }
}

fn other_editor() -> AppItem {
    let mut other = pin();
    other.id = "portable".into();
    if let AppTarget::Executable { path, .. } = &mut other.target {
        *path = "D:/Portable/Editor.exe".into();
    }
    other
}

#[test]
fn exact_path_beats_a_different_installation_with_the_same_executable_name() {
    for pins in [[other_editor(), pin()], [pin(), other_editor()]] {
        let entries = merge_taskbar_entries(&pins, &[window(42, "editor")], &[]);
        assert_eq!(entries.len(), 2);
        let owner = entries
            .iter()
            .find(|e| e.primary_hwnd() == Some(42))
            .unwrap();
        assert_eq!(owner.key, "editor-pin");
    }
}

#[test]
fn ambiguous_stems_leave_an_unrelated_installation_unpinned() {
    let mut unrelated = window(7, "editor");
    unrelated.exe_path = "E:/Other/Editor.exe".into();
    let entries = merge_taskbar_entries(&[pin(), other_editor()], &[unrelated], &[]);
    assert_eq!(entries.len(), 3);
    assert!(entries[..2].iter().all(|entry| entry.windows.is_empty()));
    assert!(!entries[2].is_pinned);
    assert_eq!(entries[2].primary_hwnd(), Some(7));
}

#[test]
fn exact_shell_identity_beats_the_executable_and_weak_aliases() {
    let mut shell_pin = pin();
    shell_pin.id = "package".into();
    shell_pin.target = AppTarget::ShellApp {
        aumid: "Company.Editor_123!Main".into(),
    };
    let mut editor = window(8, "Editor");
    editor.aumid = Some("company.editor_123!main".into());
    let entries = merge_taskbar_entries(&[other_editor(), pin(), shell_pin], &[editor], &[]);
    assert_eq!(entries[2].primary_hwnd(), Some(8));
    assert!(entries[..2].iter().all(|entry| entry.windows.is_empty()));
}

#[test]
fn colliding_imported_pin_ids_and_running_keys_never_share_a_slot_or_command() {
    use std::collections::HashSet;
    let win = window(73, "other");
    let running_key = merge_taskbar_entries(&[], std::slice::from_ref(&win), &[])[0]
        .key
        .clone();
    let mut pins = Vec::new();
    for (i, id) in ["repeat", "repeat", &running_key, "", "pin:0", "ordinary"]
        .into_iter()
        .enumerate()
    {
        let mut item = pin();
        item.id = id.into();
        item.name = format!("Entry {i}");
        item.target = AppTarget::ShellApp {
            aumid: format!("Suite.App{i}"),
        };
        pins.push(item);
    }
    pins.push(pins[0].clone());
    let original = pins.clone();
    let entries = merge_taskbar_entries(&pins, std::slice::from_ref(&win), &[]);
    assert_eq!(entries.len(), pins.len() + 1);
    let unique: HashSet<_> = entries.iter().map(|entry| &entry.key).collect();
    assert_eq!(
        unique.len(),
        entries.len(),
        "duplicate command keys {unique:?}"
    );
    assert!(!entries.iter().any(|e| e.key.is_empty()));
    assert_eq!(entries[5].key, "ordinary");
    assert_eq!(entries.last().unwrap().key, running_key);
    assert_eq!(pins, original);
    check_hits(&entries, 1920., 1.);
    let without = merge_taskbar_entries(&pins, &[], &[]);
    assert_eq!(without, entries[..pins.len()]);
}

#[test]
fn unpin_menus_resolve_exact_targets_after_reordering_or_reject_stale_actions() {
    use deck_core::taskbar::{build_item_context_menu, resolve_pin, TaskbarMenuCmd};
    let mut other = pin();
    other.name = "Another editor".into();
    other.target = AppTarget::ShellApp {
        aumid: "other".into(),
    };
    let mut pins = vec![pin(), other, pin()];
    let entries = merge_taskbar_entries(&pins, &[window(4, "third")], &[]);
    for (i, entry) in entries.iter().enumerate() {
        let menu = build_item_context_menu(entry);
        let key = menu.iter().find_map(|command| match &command.cmd {
            TaskbarMenuCmd::UnpinFromTaskbar(key) => Some(key),
            _ => None,
        });
        if i < pins.len() {
            assert_eq!(resolve_pin(&pins, &entries, key.unwrap()), Some(i));
        } else {
            assert!(key.is_none());
            assert_eq!(resolve_pin(&pins, &entries, &entry.key), None);
        }
    }
    let key = &entries[1].key;
    pins.swap(0, 1);
    assert_eq!(resolve_pin(&pins, &entries, key), None);
    let updated = merge_taskbar_entries(&pins, &[], &[]);
    assert_eq!(resolve_pin(&pins, &updated, key), Some(0));
    pins.remove(0);
    assert_eq!(resolve_pin(&pins, &updated, key), None);
    assert_eq!(
        resolve_pin(&pins, &merge_taskbar_entries(&pins, &[], &[]), key),
        None
    );
}

#[test]
fn shared_executable_with_different_profiles_cannot_capture_an_unrelated_window() {
    let mut personal = pin();
    if let AppTarget::Executable { args, workdir, .. } = &mut personal.target {
        *args = "--profile Personal".into();
        *workdir = "C:/Users/One".into();
    }
    let mut app = window(22, "editor");
    app.is_active = true;
    let mut second = personal.clone();
    second.id = "second".into();
    for (arg, dir) in [
        ("--profile personal", "C:/Users/One"),
        ("--profile Personal", "C:/Users/Two"),
        ("", ""),
    ] {
        if let AppTarget::Executable { args, workdir, .. } = &mut second.target {
            *args = arg.into();
            *workdir = dir.into();
        }
        for pins in [
            [personal.clone(), second.clone()],
            [second.clone(), personal.clone()],
        ] {
            let entries = merge_taskbar_entries(&pins, std::slice::from_ref(&app), &[]);
            assert_eq!(entries.len(), 3, "{arg}, {dir}");
            assert!(entries[..2]
                .iter()
                .all(|e| e.windows.is_empty() && !e.is_active));
            assert!(!entries[2].is_pinned && entries[2].is_active);
            assert_eq!(entries[2].windows, std::slice::from_ref(&app));
        }
    }
    let mut alias = personal.clone();
    alias.id = "alias".into();
    if let AppTarget::Executable { path, workdir, .. } = &mut alias.target {
        *path = r"C:\Tools\editor.exe".into();
        *workdir = r"c:\users\ONE".into();
    }
    let entries =
        merge_taskbar_entries(&[personal.clone(), alias], std::slice::from_ref(&app), &[]);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].windows, std::slice::from_ref(&app));
    assert!(entries[1].windows.is_empty());

    let mut shell = pin();
    shell.id = "shell".into();
    shell.target = AppTarget::ShellApp {
        aumid: "Suite.Editor".into(),
    };
    app.aumid = Some("Suite.Editor".into());
    let entries = merge_taskbar_entries(&[personal, second, shell], &[app], &[]);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[2].windows[0].hwnd, 22);
}
