use deck_core::store::{format_hotkey, load_board, save_board};
use deck_core::{HotkeySpec, BOARD_VERSION, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use std::collections::HashSet;
use std::fs;

#[test]
fn shipped_shortcuts_have_unique_visible_labels_and_survive_both_layout_versions() {
    let root = std::env::temp_dir().join(format!("deck-hotkey-roundtrip-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let initial = root.join("initial.json");
    let saved = root.join("saved.json");
    let mut specs = HashSet::new();
    let mut labels = HashSet::new();
    for &spec in HotkeySpec::presets() {
        let text = format_hotkey(spec);
        assert!(!text.trim().is_empty() && !text.contains("VK_"), "{spec:?}");
        assert!(
            specs.insert((spec.modifiers, spec.vk)),
            "duplicate preset {spec:?}"
        );
        assert!(labels.insert(text.clone()), "duplicate label {text}");
        for version in [1, 2] {
            let doc = serde_json::json!({"version":version,"pages":[{"id":"test"}],"settings":{"hotkey":spec}});
            fs::write(&initial, serde_json::to_vec(&doc).unwrap()).unwrap();
            let board = load_board(&initial).unwrap();
            assert_eq!(board.settings.hotkey, spec);
            assert_eq!(board.version, BOARD_VERSION);
            save_board(&saved, &board).unwrap();
            let loaded = load_board(&saved).unwrap();
            assert_eq!(loaded.settings.hotkey, spec);
            assert_eq!(format_hotkey(loaded.settings.hotkey), text);
        }
    }
    for expected in [
        "Alt + Space",
        "Ctrl + Space",
        "Win + Shift + Space",
        "Ctrl + Alt + Space",
        "Alt + Q",
        "F8",
        "F9",
        "F10",
    ] {
        assert!(labels.contains(expected), "missing {expected}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn modifier_order_and_unknown_key_formats_do_not_depend_on_registration() {
    let modifiers = MOD_ALT | MOD_CONTROL | MOD_WIN | MOD_SHIFT;
    for (vk, label) in [
        (0x0D, "Enter"),
        (0x09, "Tab"),
        (0x1b, "Esc"),
        (0x70, "F1"),
        (0x7B, "F12"),
        (0x30, "0"),
        (0x41, "A"),
        (0xC0, "\x60"),
        (0x07, "VK_07"),
        (0xEF, "VK_EF"),
    ] {
        assert_eq!(
            format_hotkey(HotkeySpec { modifiers, vk }),
            format!("Win + Ctrl + Alt + Shift + {label}")
        );
        assert_eq!(format_hotkey(HotkeySpec { modifiers: 0, vk }), label);
    }
}
