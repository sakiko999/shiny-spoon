use deck_core::store::{load_board, save_board};
use deck_core::Board;
use std::fs;

#[test]
fn overwrite_preserves_unrelated_temp_file_and_reloads_new_board() {
    let dir = std::env::temp_dir().join(format!("deck-overwrite-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("board.json");
    let stale = dir.join("board.json.tmp");
    fs::write(&stale, b"pending recovery").unwrap();
    let mut board = Board::default();
    save_board(&path, &board).unwrap();
    board.pages[0].id = "new-layout".into();
    save_board(&path, &board).unwrap();
    assert_eq!(load_board(&path).unwrap().pages[0].id, "new-layout");
    assert_eq!(fs::read(&stale).unwrap(), b"pending recovery");
    fs::remove_file(stale).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn first_run_is_distinct_from_invalid_or_unreadable_data() {
    let dir = std::env::temp_dir().join(format!("deck-load-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("board.json");
    assert_eq!(load_board(&path).unwrap(), Board::default());
    assert!(!path.exists());
    assert!(load_board(&dir).is_err());
    for malformed in [
        "{",
        "{}",
        r#"{"pages":"wrong"}"#,
        r#"{"version":99999,"pages":[]}"#,
        r#"{"version":0,"pages":[]}"#,
    ] {
        fs::write(&path, malformed).unwrap();
        assert_eq!(
            load_board(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), malformed);
    }
    fs::write(&path, r#"{"version":1,"pages":[]}"#).unwrap();
    assert_eq!(load_board(&path).unwrap().pages.len(), 1);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_sharing_violation_keeps_original_layout() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = std::env::temp_dir().join(format!("deck-sharing-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("board.json");
    let mut board = Board::default();
    save_board(&path, &board).unwrap();
    let original = fs::read(&path).unwrap();
    // Simulate a reader that does not grant FILE_SHARE_DELETE.
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    board.pages[0].id = "unsaved".into();
    assert!(save_board(&path, &board).is_err());
    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

struct Profile(std::path::PathBuf);

impl Profile {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deck-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn file(&self) -> std::path::PathBuf {
        self.0.join("board.json")
    }
    fn backup(&self, slot: usize) -> std::path::PathBuf {
        self.0.join(format!("board.json.{slot}.bak"))
    }
    fn save(&self, label: &str) -> std::io::Result<()> {
        let mut board = Board::default();
        board.pages[0].id = label.to_owned();
        deck_core::store::save_board_with_backups(&self.file(), &board)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn rotation_keeps_three_readable_layouts_without_churning_on_unchanged_saves() {
    let profile = Profile::new("rotation");
    for label in ["a", "b", "c", "d", "e", "e", "e"] {
        profile.save(label).unwrap();
    }
    for (slot, expected) in [(1, "d"), (2, "c"), (3, "b")] {
        let recovered = load_board(&profile.backup(slot)).unwrap();
        assert_eq!(recovered.pages[0].id, expected);
    }
    assert_eq!(fs::read_dir(&profile.0).unwrap().count(), 4);
    assert!(deck_core::store::restore_board_backup(&profile.file()).is_err());
    assert_eq!(load_board(&profile.file()).unwrap().pages[0].id, "e");
}

#[test]
fn explicit_recovery_skips_bad_backups_and_preserves_damaged_bytes() {
    let profile = Profile::new("recover");
    for label in ["a", "b", "c", "d"] {
        profile.save(label).unwrap();
    }
    let path = profile.file();
    let damaged = [0xff, b'{'];
    fs::write(&path, damaged).unwrap();
    fs::write(profile.backup(1), b"truncated").unwrap();
    assert!(load_board(&path).is_err());
    assert!(profile.save("accidental default").is_err());
    assert_eq!(fs::read(&path).unwrap(), damaged);
    assert_eq!(
        deck_core::store::restore_board_backup(&path).unwrap(),
        profile.backup(2)
    );
    assert_eq!(load_board(&path).unwrap().pages[0].id, "b");
    let archived = profile.0.join("board.json.damaged.1");
    assert_eq!(fs::read(&archived).unwrap(), damaged);
    fs::write(&path, b"{").unwrap();
    deck_core::store::restore_board_backup(&path).unwrap();
    assert_eq!(fs::read(&archived).unwrap(), damaged);
    assert_eq!(
        fs::read(profile.0.join("board.json.damaged.2")).unwrap(),
        b"{"
    );
}

#[test]
fn missing_primary_with_history_requires_explicit_recovery() {
    let profile = Profile::new("lost");
    profile.save("original").unwrap();
    profile.save("updated").unwrap();
    let path = profile.file();
    fs::remove_file(&path).unwrap();
    assert!(load_board(&path).is_err());
    assert!(profile.save("accidental default").is_err());
    assert!(!path.exists());
    deck_core::store::restore_board_backup(&path).unwrap();
    assert_eq!(load_board(&path).unwrap().pages[0].id, "original");
}

#[test]
fn recovery_refuses_unknown_future_format_even_when_payload_is_incompatible() {
    let profile = Profile::new("future");
    profile.save("before").unwrap();
    profile.save("after").unwrap();
    let future = br#"{"version":999,"pages":{"new":true}}"#;
    fs::write(profile.file(), future).unwrap();
    assert!(deck_core::store::restore_board_backup(&profile.file()).is_err());
    assert!(profile.save("downgrade").is_err());
    assert_eq!(fs::read(profile.file()).unwrap(), future);
    assert_eq!(
        load_board(&profile.backup(1)).unwrap().pages[0].id,
        "before"
    );
}

#[test]
fn backup_failure_and_exhausted_history_leave_primary_untouched() {
    let profile = Profile::new("blocked");
    profile.save("original").unwrap();
    fs::create_dir(profile.backup(1)).unwrap();
    assert!(profile.save("change").is_err());
    assert_eq!(load_board(&profile.file()).unwrap().pages[0].id, "original");
    fs::remove_dir(profile.backup(1)).unwrap();
    fs::write(profile.file(), b"invalid").unwrap();
    fs::write(profile.backup(2), b"also invalid").unwrap();
    assert!(deck_core::store::restore_board_backup(&profile.file()).is_err());
    assert_eq!(fs::read(profile.file()).unwrap(), b"invalid");
}

#[cfg(windows)]
#[test]
fn retry_after_sharing_violation_does_not_evict_another_generation() {
    use std::os::windows::fs::OpenOptionsExt;
    let profile = Profile::new("busy-profile");
    for label in ["a", "b", "c"] {
        profile.save(label).unwrap();
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(profile.file())
        .unwrap();
    assert!(profile.save("d").is_err());
    assert!(profile.save("d").is_err());
    drop(file);
    assert_eq!(load_board(&profile.file()).unwrap().pages[0].id, "c");
    profile.save("d").unwrap();
    for (n, label) in [(1, "c"), (2, "b"), (3, "a")] {
        assert_eq!(load_board(&profile.backup(n)).unwrap().pages[0].id, label);
    }
}

#[test]
fn loaded_profile_never_overwrites_an_external_edit_or_rotates_its_history() {
    use deck_core::store::BoardFile;
    let profile = Profile::new("external-edit");
    for label in ["a", "b", "c", "d"] {
        profile.save(label).unwrap();
    }
    let path = profile.file();
    let history = [1, 2, 3].map(|i| fs::read(profile.backup(i)).unwrap());
    let (mut file, board) = BoardFile::open(&path).unwrap();
    let mut edited = board.unwrap();
    edited.pages[0].id = "local changes".into();
    let baseline = fs::read(&path).unwrap();
    let external = [baseline.as_slice(), b"\n"].concat();
    fs::write(&path, &external).unwrap();
    for _ in 0..2 {
        let error = file.save(&edited).unwrap_err();
        assert!(error.to_string().contains("changed"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), external);
        assert_eq!(
            [1, 2, 3].map(|i| fs::read(profile.backup(i)).unwrap()),
            history
        );
    }
    fs::write(&path, &baseline).unwrap();
    file.save(&edited).unwrap();
    file.save(&edited).unwrap();
    assert_eq!(load_board(&path).unwrap(), edited);
    assert_eq!(fs::read(profile.backup(1)).unwrap(), baseline);
    edited.pages[0].id = "second change".into();
    file.save(&edited).unwrap();
    assert_eq!(
        load_board(&profile.backup(1)).unwrap().pages[0].id,
        "local changes"
    );
}

#[test]
fn discovering_apps_or_migrating_an_old_board_cannot_replace_a_newer_layout() {
    use deck_core::store::BoardFile;
    let profile = Profile::new("startup-conflict");
    let path = profile.file();
    let (mut fresh, existing) = BoardFile::open(&path).unwrap();
    assert!(existing.is_none());
    let legacy = br#"{"version":1,"pages":[{"id":"migrate"}]}"#;
    fs::write(&path, legacy).unwrap();
    assert!(fresh.save(&Board::default()).is_err());
    assert_eq!(fs::read(&path).unwrap(), legacy);
    let (mut file, board) = BoardFile::open(&path).unwrap();
    let board = board.unwrap();
    fs::remove_file(&path).unwrap();
    assert!(file.save(&board).is_err());
    assert!(!path.exists());
    let external = br#"{"version":2,"pages":[{"id":"remote"}]}"#;
    fs::write(&path, external).unwrap();
    assert!(file.save(&board).is_err());
    assert_eq!(fs::read(&path).unwrap(), external);
    assert!(!profile.backup(1).exists());
}

#[test]
fn conflicting_edits_survive_exit_separately_from_primary_and_regular_backups() {
    use deck_core::store::BoardFile;
    let profile = Profile::new("conflict-recovery");
    profile.save("baseline").unwrap();
    let path = profile.file();
    let (mut file, board) = BoardFile::open(&path).unwrap();
    let mut board = board.unwrap();
    let remote = br#"{"version":2,"pages":[{"id":"remote"}]}"#;
    fs::write(&path, remote).unwrap();
    let prior = profile.0.join("board.json.unsaved.1");
    fs::write(&prior, b"already here").unwrap();
    board.pages[0].id = "first local edit".to_string();
    assert!(file.save(&board).is_err());
    let first = file.preserve_unsaved(&board).unwrap();
    assert_eq!(first, profile.0.join("board.json.unsaved.2"));
    assert_eq!(load_board(&first).unwrap(), board);
    // Retrying without more edits doesn't create an extra copy.
    assert_eq!(file.finish_unsaved(&board).unwrap(), Some(first.clone()));
    board.pages[0].id = "final local edit".to_string();
    let last = file.finish_unsaved(&board).unwrap().unwrap();
    assert_ne!(last, first);
    assert_eq!(load_board(&last).unwrap(), board);
    fs::write(&last, b"user moved their own file here").unwrap();
    let preserved = file.finish_unsaved(&board).unwrap().unwrap();
    assert_ne!(last, preserved);
    assert_eq!(fs::read(&last).unwrap(), b"user moved their own file here");
    assert_eq!(fs::read(&prior).unwrap(), b"already here");
    assert_eq!(fs::read(&path).unwrap(), remote);
    assert!(!profile.backup(1).exists());
    fs::remove_file(&path).unwrap();
    assert!(deck_core::store::restore_board_backup(&path).is_err());
    assert!(!path.exists());
}

#[test]
fn a_lifted_write_block_is_retried_at_exit_without_creating_more_uncommitted_copies() {
    use deck_core::store::BoardFile;
    let profile = Profile::new("retry-on-exit");
    profile.save("baseline").unwrap();
    let (mut file, board) = BoardFile::open(&profile.file()).unwrap();
    let mut board = board.unwrap();
    fs::create_dir(profile.backup(1)).unwrap();
    board.pages[0].id = "edit".to_string();
    assert!(file.save(&board).is_err());
    let first = file.preserve_unsaved(&board).unwrap();
    fs::remove_dir(profile.backup(1)).unwrap();
    board.pages[0].id = "latest".to_string();
    assert_eq!(file.finish_unsaved(&board).unwrap(), None);
    assert_eq!(load_board(&profile.file()).unwrap(), board);
    assert_eq!(
        load_board(&profile.backup(1)).unwrap().pages[0].id,
        "baseline"
    );
    assert_eq!(load_board(&first).unwrap().pages[0].id, "edit");
    assert_eq!(fs::read_dir(&profile.0).unwrap().count(), 3);
}

#[test]
fn nonfinite_settings_cannot_replace_the_layout_or_enter_its_history() {
    use deck_core::store::BoardFile;
    let profile = Profile::new("invalid-floats");
    for name in ["A", "B", "C", "D"] {
        profile.save(name).unwrap();
    }
    let path = profile.file();
    let snapshot = || {
        (0..=3)
            .map(|i| {
                fs::read(if i == 0 {
                    path.clone()
                } else {
                    profile.backup(i)
                })
                .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let committed = snapshot();
    let (mut file, board) = BoardFile::open(&path).unwrap();
    let board = board.unwrap();
    let export = profile.0.join("export.json");
    for value in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
        for field in 0..3 {
            let mut bad = board.clone();
            match field {
                0 => bad.settings.icon_size = value,
                1 => bad.settings.ui_scale = value,
                _ => bad.background.dim_opacity = value,
            }
            assert!(file.save(&bad).is_err(), "saved field {field} as {value}");
            assert!(file.preserve_unsaved(&bad).is_err());
            assert!(save_board(&export, &bad).is_err());
            assert_eq!(snapshot(), committed);
            assert_eq!(fs::read_dir(&profile.0).unwrap().count(), 4);
        }
    }
    let mut valid = board;
    valid.pages[0].id = "E".into();
    file.save(&valid).unwrap();
    assert_eq!(load_board(&path).unwrap(), valid);
    assert_eq!(&snapshot()[1..], &committed[..3]);
}

#[test]
fn overflowing_profile_numbers_are_never_rewritten_or_restored() {
    use deck_core::{
        diagnostics::ProfileReport,
        store::{restore_board_backup, BoardFile},
    };
    let profile = Profile::new("overflow-numbers");
    for field in [
        r#""settings":{"icon_size":1e70}"#,
        r#""settings":{"ui_scale":-1e90}"#,
        r#""background":{"dim_opacity":1e42}"#,
    ] {
        let raw = format!(r#"{{"version":2,"pages":[],{field}}}"#);
        fs::write(profile.file(), raw.as_bytes()).unwrap();
        assert!(
            BoardFile::open(&profile.file()).is_err(),
            "accepted {field}"
        );
        assert!(!ProfileReport::inspect(&profile.0, false).ok());
        assert_eq!(fs::read(profile.file()).unwrap(), raw.as_bytes());
        fs::rename(profile.file(), profile.backup(1)).unwrap();
        assert!(restore_board_backup(&profile.file()).is_err());
        assert!(!profile.file().exists());
        fs::remove_file(profile.backup(1)).unwrap();
    }
}

#[test]
fn unsaved_edits_without_a_primary_block_reseeding_but_allow_the_original_writer_to_retry() {
    use deck_core::store::{load_existing_board, restore_board_backup, BoardFile};
    let profile = Profile::new("unsaved-only");
    let path = profile.file();
    let (mut writer, initial) = BoardFile::open(&path).unwrap();
    assert!(initial.is_none());
    let mut edits = Board::default();
    edits.pages[0].id = "Not yet committed".into();
    let pending = writer.preserve_unsaved(&edits).unwrap();
    let bytes = fs::read(&pending).unwrap();
    assert!(load_existing_board(&path).is_err());
    assert!(BoardFile::open(&path).is_err());
    assert!(profile.save("new layout").is_err());
    assert!(restore_board_backup(&path).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read(&pending).unwrap(), bytes);
    assert_eq!(writer.finish_unsaved(&edits).unwrap(), None);
    assert_eq!(BoardFile::open(&path).unwrap().1.unwrap(), edits);
    assert_eq!(fs::read(&pending).unwrap(), bytes);
    assert!(!profile.backup(1).exists());
}

#[test]
fn startup_and_diagnostics_agree_on_numbered_unsaved_files_only() {
    use deck_core::diagnostics::ProfileReport;
    use deck_core::store::BoardFile;
    let profile = Profile::new("unsaved-filter");
    let path = profile.file();
    for name in [
        "board.json.unsaved.notes",
        "board.json.unsaved.0",
        "other.json.unsaved.1",
        "board.json.unsaved.3.bak",
    ] {
        fs::write(profile.0.join(name), b"other").unwrap();
    }
    fs::create_dir(profile.0.join("board.json.unsaved.1")).unwrap();
    assert!(ProfileReport::inspect(&profile.0, false).ok());
    let (mut writer, initial) = BoardFile::open(&path).unwrap();
    assert!(initial.is_none());
    let preserved = profile.0.join("board.json.unsaved.7");
    fs::write(&preserved, b"broken or incomplete").unwrap();
    assert!(!ProfileReport::inspect(&profile.0, false).ok());
    assert!(writer.save(&Board::default()).is_err());
    assert!(BoardFile::open(&path).is_err());
    assert_eq!(fs::read(&preserved).unwrap(), b"broken or incomplete");
    assert!(!path.exists());
}
