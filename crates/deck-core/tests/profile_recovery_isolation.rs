use deck_core::{
    diagnostics::ProfileReport,
    shell::{ShellJournal, TaskbarSnapshot, STATE_FILE_NAME},
    store::{load_board, restore_board_backup, BoardFile},
    Board,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::PathBuf};

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("private-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn layouts(&self) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(&self.0)
            .unwrap()
            .map(Result::unwrap)
            .filter(|file| file.file_name() != STATE_FILE_NAME)
            .map(|file| {
                (
                    file.file_name().into_string().unwrap(),
                    fs::read(file.path()).unwrap(),
                )
            })
            .collect()
    }

    fn inspect(&self, running: bool, shell: &str, action: &str, unsaved: usize) {
        let before = self.layouts();
        let path = self.0.join(STATE_FILE_NAME);
        let journal = fs::read(&path).ok();
        let report = ProfileReport::inspect(&self.0, running);
        assert!(!report.ok());
        let raw = report.json();
        assert!(!raw.contains("private"));
        let data: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(data["instance_running"], running);
        assert_eq!(data["shell"], shell);
        assert_eq!(data["layout"]["action"], action);
        assert_eq!(data["layout"]["unsaved"], unsaved);
        assert_eq!(self.layouts(), before);
        assert_eq!(fs::read(path).ok(), journal);
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn recovery_after_conflicting_saves_keeps_unrelated_desktop_and_edit_evidence() {
    let profile = Profile::new();
    let primary = profile.0.join("board.json");
    let state = profile.0.join(STATE_FILE_NAME);
    let (mut editor, initial) = BoardFile::open(&primary).unwrap();
    assert!(initial.is_none());
    let mut board = Board::default();
    board.pages[0].id = "private-original".into();
    editor.save(&board).unwrap();
    let original = fs::read(&primary).unwrap();
    let before = profile.layouts();
    let snapshot = TaskbarSnapshot {
        state: 3,
        visibility: BTreeMap::from([("private-display".into(), false)]),
    };
    let journal = ShellJournal::prepare(&state, Some(snapshot), Some(true)).unwrap();
    let snapshot = fs::read(&state).unwrap();
    assert_eq!(profile.layouts(), before);
    profile.inspect(true, "in_use", "none", 0);

    board.pages[0].id = "private-local".into();
    let (mut other, copy) = BoardFile::open(&primary).unwrap();
    let mut external = copy.unwrap();
    external.pages[0].id = "private-external".into();
    other.save(&external).unwrap();
    let external_files = profile.layouts();
    assert!(editor.save(&board).is_err());
    assert_eq!(profile.layouts(), external_files);
    let draft = editor.finish_unsaved(&board).unwrap().unwrap();
    assert_eq!(load_board(&draft).unwrap(), board);
    assert_eq!(load_board(&primary).unwrap(), external);
    assert_eq!(fs::read(&state).unwrap(), snapshot);
    profile.inspect(false, "pending_restore", "none", 1);

    let layouts = profile.layouts();
    journal.clone().finish(&state, false, true).unwrap();
    assert!(journal.finish(&state, true, true).is_err());
    assert_eq!(profile.layouts(), layouts);
    let partial = ShellJournal::read(&state).unwrap().unwrap();
    assert!(partial.taskbar_hidden);
    assert!(!partial.taskbar_was_visible("private-display"));
    assert!(!partial.desktop_icons_hidden);
    let log = fs::read(&state).unwrap();

    fs::write(&primary, b"{private-damaged").unwrap();
    profile.inspect(false, "pending_restore", "recover_layout", 1);
    let backup = restore_board_backup(&primary).unwrap();
    assert_eq!(fs::read(backup).unwrap(), original);
    assert_eq!(fs::read(&primary).unwrap(), original);
    assert_eq!(
        fs::read(profile.0.join("board.json.damaged.1")).unwrap(),
        b"{private-damaged"
    );
    assert_eq!(load_board(&draft).unwrap(), board);
    assert_eq!(fs::read(&state).unwrap(), log);

    let restored = profile.layouts();
    partial.finish(&state, true, false).unwrap();
    assert!(!state.try_exists().unwrap());
    assert_eq!(profile.layouts(), restored);
    profile.inspect(false, "clear", "none", 1);
}
