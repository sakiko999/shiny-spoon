use deck_core::{
    taskbar::{merge_taskbar_entries, resolve_pin, RunningWindow, TaskbarEntry},
    AppItem, AppTarget,
};

fn pin(id: &str, profile: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: "Browser".into(),
        target: AppTarget::Executable {
            path: r"C:\Tools\browser.exe".into(),
            args: format!("--profile {profile}"),
            workdir: String::new(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

fn running(id: isize) -> RunningWindow {
    RunningWindow {
        hwnd: id,
        title: format!("Other {id}"),
        exe_path: format!(r"C:\Tools\other{id}.exe"),
        aumid: None,
        is_active: false,
        is_minimized: false,
        is_flashing: false,
        monitor_idx: 0,
    }
}

fn check_fresh(pins: &[AppItem], entries: &[TaskbarEntry]) {
    for (i, entry) in entries.iter().enumerate() {
        let pos = resolve_pin(pins, entries, &entry.key);
        if let Some(pin) = pins.get(i) {
            assert_eq!(pos, Some(i));
            assert_eq!(entry.target, pin.target);
        } else {
            assert_eq!(pos, None);
        }
    }
}

#[test]
fn stale_pin_entries_are_rejected_after_reordering_replacement_or_id_reuse() {
    let original = [
        pin("a", "A"),
        pin("b", "B"),
        pin("b", "C"),
        pin("", "D"),
        pin("exe:reserved", "E"),
    ];
    let old = merge_taskbar_entries(&original, &[running(1), running(2)], &[]);
    let prev_order: Vec<_> = old
        .iter()
        .filter(|e| !e.is_pinned)
        .map(|e| e.key.clone())
        .collect();
    check_fresh(&original, &old);

    for i in 0..original.len() {
        let mut changed = original.to_vec();
        changed[i] = pin(&original[i].id, "New");
        let mut removed = original.to_vec();
        removed.remove(i);
        let mut swapped = original.to_vec();
        swapped.swap(i, (i + 1) % original.len());
        for pins in [changed, removed, swapped] {
            assert_eq!(resolve_pin(&pins, &old, &old[i].key), None);
            for entry in &old {
                if let Some(index) = resolve_pin(&pins, &old, &entry.key) {
                    assert_eq!(entry.pin_index, Some(index));
                    assert_eq!(pins[index], original[index]);
                }
            }
            let fresh = merge_taskbar_entries(&pins, &[running(3), running(2)], &prev_order);
            check_fresh(&pins, &fresh);
            for key in &prev_order {
                assert!(resolve_pin(&pins, &fresh, key).is_none());
            }
        }
    }
    let fresh = merge_taskbar_entries(&original, &[running(3), running(2)], &prev_order);
    for (i, entry) in old.iter().take(original.len()).enumerate() {
        assert_eq!(resolve_pin(&original, &fresh, &entry.key), Some(i));
    }
}
