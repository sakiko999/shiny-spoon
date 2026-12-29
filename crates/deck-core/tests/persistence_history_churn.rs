use deck_core::{
    store::{load_board, BoardFile},
    Board,
};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
};

struct Profile(PathBuf);

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn check(root: &Path, history: &VecDeque<Vec<u8>>, drafts: &[Board]) {
    let path = root.join("board.json");
    assert_eq!(fs::read(path).unwrap(), history[0]);
    for i in 1..=3 {
        let slot = root.join(format!("board.json.{i}.bak"));
        match history.get(i) {
            Some(bytes) => assert_eq!(&fs::read(slot).unwrap(), bytes),
            None => assert!(!slot.try_exists().unwrap()),
        }
    }
    for (i, draft) in drafts.iter().enumerate() {
        let saved = root.join(format!("board.json.unsaved.{}", i + 1));
        assert_eq!(load_board(&saved).unwrap(), *draft);
    }
    assert_eq!(
        fs::read_dir(root).unwrap().count(),
        history.len() + drafts.len()
    );
}

#[test]
fn only_committed_changes_move_history_under_repeated_saves_and_conflicts() {
    let dir = std::env::temp_dir().join(format!("deck-churn-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let root = Profile(dir);
    let path = root.0.join("board.json");
    let mut board = Board::default();
    let mut history = VecDeque::new();
    let mut drafts = vec![];
    let (mut file, first) = BoardFile::open(&path).unwrap();
    assert!(first.is_none());
    for step in 0..36 {
        board.pages[0].id = format!("edit-{step}");
        file.save(&board).unwrap();
        history.push_front(serde_json::to_vec_pretty(&board).unwrap());
        history.truncate(4);
        check(&root.0, &history, &drafts);
        file.save(&board).unwrap();
        check(&root.0, &history, &drafts);

        if step % 5 == 3 {
            let mut external = board.clone();
            external.pages[0].id = format!("external-{step}");
            let bytes = serde_json::to_vec(&external).unwrap();
            fs::write(&path, &bytes).unwrap();
            history[0] = bytes;
            assert!(file.save(&board).is_err());
            board.pages[0].id = format!("draft-{step}");
            assert!(file.save(&board).is_err());
            check(&root.0, &history, &drafts);
            let copy = file.preserve_unsaved(&board).unwrap();
            assert_eq!(file.finish_unsaved(&board).unwrap().as_ref(), Some(&copy));
            drafts.push(board.clone());
            check(&root.0, &history, &drafts);

            let (reopened, latest) = BoardFile::open(&path).unwrap();
            assert_eq!(latest.as_ref(), Some(&external));
            file = reopened;
            board = external;
        }
    }
    assert_eq!(drafts.len(), 7);
}
