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
