use deck_core::{diagnostics::ProfileReport, store::restore_board_backup};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};
const CURRENT: &[u8] = br#"{"version":2,"pages":[{"id":"PRIVATE-BUSINESS-NAME"}]}"#;
const LEGACY: &[u8] = br#"{"version":1,"pages":[{"id":"PRIVATE-APP"}]}"#;
const FUTURE: &[u8] = br#"{"version":4444,"pages":"PRIVATE-FUTURE"}"#;
const JOURNAL: &[u8] = br#"{"taskbar_state":3,"taskbar_hidden":true,"desktop_icons_hidden":true,"desktop_icons_were_visible":false}"#;

struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "PRIVATE-dir-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join(name), bytes).unwrap();
    }
    fn inspect(&self) -> Value {
        let report = ProfileReport::inspect(&self.0, false);
        let raw = report.json();
        assert!(!raw.contains("PRIVATE"));
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(report.ok(), parsed["ok"]);
        parsed
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn inspection_of_missing_or_legacy_profiles_does_not_populate_or_migrate() {
    let root = Profile::new();
    let missing = root.0.join("nowhere");
    let report = ProfileReport::inspect(&missing, false);
    assert!(report.ok());
    assert!(!missing.exists());
    let fresh = root.inspect();
    assert_eq!(fresh["schema"], 1);
    assert_eq!(fresh["layout"]["action"], "first_run");
    assert_eq!(
        fresh["layout"]["backups"],
        json!(["missing", "missing", "missing"])
    );
    assert_eq!(fresh["shell"], "clear");
    for (bytes, state, action) in [
        (LEGACY, "legacy", "migrate_on_start"),
        (CURRENT, "valid", "none"),
    ] {
        root.write("board.json", bytes);
        let report = root.inspect();
        assert_eq!(report["ok"], true);
        assert_eq!(report["layout"]["primary"], state);
        assert_eq!(report["layout"]["action"], action);
        assert_eq!(fs::read(root.0.join("board.json")).unwrap(), bytes);
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    }
}

#[test]
fn advertised_recovery_matches_the_real_candidate_without_exposing_layout_data() {
    let root = Profile::new();
    root.write("board.json.1.bak", b"{PRIVATE");
    root.write("board.json.2.bak", LEGACY);
    root.write("board.json.3.bak", CURRENT);
    for expected in ["missing", "invalid"] {
        if expected == "invalid" {
            root.write("board.json", b"{PRIVATE");
        }
        let report = root.inspect();
        assert_eq!(report["ok"], false);
        let layout = &report["layout"];
        assert_eq!(layout["primary"], expected);
        assert_eq!(layout["backups"], json!(["invalid", "legacy", "valid"]));
        assert_eq!(layout["action"], "recover_layout");
        assert_eq!(layout["recover_from"], 2);
    }
    assert_eq!(
        restore_board_backup(&root.0.join("board.json")).unwrap(),
        root.0.join("board.json.2.bak")
    );
    let after = root.inspect();
    assert!(after["layout"]["recover_from"].is_null());
    assert_eq!(after["layout"]["primary"], "legacy");
}

#[test]
fn newer_or_unreadable_data_never_recommends_overwriting_the_primary() {
    let root = Profile::new();
    root.write("board.json", FUTURE);
    root.write("board.json.1.bak", CURRENT);
    let report = root.inspect();
    assert_eq!(report["layout"]["primary"], "newer");
    assert_eq!(report["layout"]["action"], "upgrade_required");
    assert!(report["layout"]["recover_from"].is_null());
    assert!(!report["ok"].as_bool().unwrap());
    fs::remove_file(root.0.join("board.json")).unwrap();
    fs::create_dir(root.0.join("board.json")).unwrap();
    let bad = root.inspect();
    assert_eq!(bad["layout"]["primary"], "unreadable");
    assert_eq!(bad["layout"]["action"], "inspect_manually");
    assert!(bad["layout"]["recover_from"].is_null());
}

#[test]
fn pending_or_broken_journals_running_instances_and_unsaved_edits_are_distinguished() {
    let root = Profile::new();
    for name in [
        "board.json.unsaved.1",
        "board.json.unsaved.3",
        "board.json.unsaved.notes",
        "board.json.damaged.1",
    ] {
        root.write(name, b"PRIVATE");
    }
    let report = root.inspect();
    assert_eq!(report["layout"]["unsaved"], 2);
    assert_eq!(report["layout"]["action"], "inspect_manually");
    root.write("board.json", CURRENT);
    root.write("native_shell_state.json", JOURNAL);
    let report = root.inspect();
    assert_eq!(report["shell"], "pending_restore");
    assert_eq!(report["ok"], false);
    let active = ProfileReport::inspect(&root.0, true);
    let report: Value = serde_json::from_str(&active.json()).unwrap();
    assert_eq!(report["shell"], "in_use");
    assert_eq!(report["instance_running"], true);
    assert!(!active.ok());
    assert_eq!(
        fs::read(root.0.join("native_shell_state.json")).unwrap(),
        JOURNAL
    );
    root.write("native_shell_state.json", b"{PRIVATE");
    assert_eq!(root.inspect()["shell"], "invalid");
}

#[test]
fn unreadable_backup_blocks_the_same_candidates_as_recovery() {
    let root = Profile::new();
    fs::create_dir(root.0.join("board.json.1.bak")).unwrap();
    root.write("board.json.2.bak", CURRENT);
    let report = root.inspect();
    assert_eq!(
        report["layout"]["backups"],
        json!(["unreadable", "valid", "missing"])
    );
    assert_eq!(report["layout"]["action"], "inspect_manually");
    assert!(report["layout"]["recover_from"].is_null());
    let path = root.0.join("board.json");
    assert!(restore_board_backup(&path).is_err());
    assert!(!path.exists());
}

#[cfg(windows)]
#[test]
fn windows_profile_scans_recognize_case_aliases_of_numbered_edits() {
    use deck_core::store::BoardFile;
    let root = Profile::new();
    root.write("BOARD.JSON.UNSAVED.42", CURRENT);
    let report = root.inspect();
    assert_eq!(report["layout"]["unsaved"], 1);
    assert_eq!(report["layout"]["action"], "inspect_manually");
    assert!(BoardFile::open(&root.0.join("board.json")).is_err());
}
