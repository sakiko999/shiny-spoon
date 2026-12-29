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
    assert_eq!(load_board(&path).pages[0].id, "new-layout");
    assert_eq!(fs::read(&stale).unwrap(), b"pending recovery");
    fs::remove_file(stale).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
