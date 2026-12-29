use deck_core::shell::{ShellJournal, TaskbarSnapshot};
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

struct Profile(PathBuf);

impl Profile {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deck-journal-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir.join("native_shell_state.json"))
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

fn taskbar(state: u32) -> TaskbarSnapshot {
    TaskbarSnapshot {
        state,
        visibility: [("main".into(), true), ("side".into(), false)].into(),
    }
}

#[test]
fn old_journal_remains_readable_and_is_not_recaptured_after_restarting_explorer() {
    let profile = Profile::new("legacy");
    let path = &profile.0;
    fs::write(
        path,
        r#"{"taskbar_state":3,"taskbar_hidden":true,
        "desktop_icons_hidden":true,"desktop_icons_were_visible":false}"#,
    )
    .unwrap();
    let original = ShellJournal::read(path).unwrap().unwrap();
    let repeated = ShellJournal::prepare(path, Some(taskbar(1)), Some(true)).unwrap();
    assert_eq!(repeated, original);
    assert_eq!(repeated.taskbar_state, 3);
    assert!(!repeated.desktop_icons_were_visible);
    assert!(repeated.taskbar_was_visible("legacy monitor"));
}

#[test]
fn update_captures_only_new_surfaces_and_completion_waits_for_both() {
    let profile = Profile::new("partial");
    let path = &profile.0;
    assert!(ShellJournal::read(path).unwrap().is_none());
    ShellJournal::prepare(path, None, Some(true)).unwrap();
    let all = ShellJournal::prepare(path, Some(taskbar(0)), Some(false)).unwrap();
    assert!(all.desktop_icons_were_visible);
    assert!(all.taskbar_hidden);
    assert_eq!(all.taskbar_state, 0);
    assert!(all.taskbar_was_visible("main"));
    assert!(!all.taskbar_was_visible("side"));

    all.finish(path, true, false).unwrap();
    let icons = ShellJournal::read(path).unwrap().unwrap();
    assert!(icons.desktop_icons_hidden && !icons.taskbar_hidden);
    let both = ShellJournal::prepare(path, Some(taskbar(3)), None).unwrap();
    assert_eq!(both.taskbar_state, 3);
    both.finish(path, false, true).unwrap();
    let remaining = ShellJournal::read(path).unwrap().unwrap();
    assert!(remaining.taskbar_hidden && !remaining.desktop_icons_hidden);
    remaining.finish(path, true, false).unwrap();
    assert!(!path.exists());
}

#[test]
fn invalid_journal_is_never_treated_as_first_use_or_replaced() {
    let profile = Profile::new("invalid");
    let path = &profile.0;
    for damaged in [
        "{",
        "{}",
        r#"{"taskbar_hidden":true}"#,
        r#"{"taskbar_state":4,"taskbar_hidden":true,"desktop_icons_hidden":false,"desktop_icons_were_visible":true}"#,
        r#"{"taskbar_state":2,"taskbar_hidden":true,"desktop_icons_hidden":false,"desktop_icons_were_visible":true,"version":99}"#,
    ] {
        fs::write(path, damaged).unwrap();
        assert_eq!(
            ShellJournal::read(path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(ShellJournal::prepare(path, Some(taskbar(1)), Some(true)).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), damaged);
    }
}

#[test]
fn stale_completion_does_not_remove_a_newer_claim() {
    let profile = Profile::new("stale");
    let path = &profile.0;
    let stale = ShellJournal::prepare(path, None, Some(true)).unwrap();
    let latest = ShellJournal::prepare(path, Some(taskbar(2)), None).unwrap();
    assert!(stale.finish(path, false, true).is_err());
    assert_eq!(ShellJournal::read(path).unwrap(), Some(latest));
}

#[test]
fn takeover_requires_a_writable_journal_and_at_least_one_surface() {
    let profile = Profile::new("write");
    let path = &profile.0;
    assert!(ShellJournal::prepare(path, None, None).is_err());
    assert!(!path.exists());
    fs::write(path, b"parent is a file").unwrap();
    assert!(ShellJournal::prepare(&path.join("state"), Some(taskbar(3)), Some(true)).is_err());
    assert_eq!(fs::read(path).unwrap(), b"parent is a file");
}
