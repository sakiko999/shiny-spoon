use deck_core::store::{load_board, save_board_with_backups};
use deck_core::{AppTarget, FolderSize, Slot, BOARD_VERSION};
use std::fs;

// v0.1 (eb3c53b) serialized folders without a size and occupied one cell per folder.
// Include both a pinned copy and a folder child pointing at the same application.
const LEGACY: &str = r#"{
  "version": 1,
  "pages": [
    {"id":"main","slots":[
      {"kind":"folder","id":"tools","name":"工作","items":[
        {"id":"term","name":"终端","target":{"type":"shell_app","aumid":"Tools.Terminal!App"}},
        {"id":"docs","name":"Documents","target":{"type":"folder_path","path":"D:/Docs"}}
      ]},
      {"kind":"app","id":"site","name":"Portal","target":{"type":"url","url":"https://example.org/Work"}}
    ]},
    {"id":"secondary","slots":[]}
  ],
  "dock":[
    {"id":"pin","name":"Terminal","target":{"type":"shell_app","aumid":"Tools.Terminal!App"}},
    {"id":"exe","name":"Tool","target":{"type":"executable","path":"D:/tool.exe","args":"--work","workdir":"D:/"}}
  ],
  "settings":{"theme":"light","hotkey":{"modifiers":3,"vk":65}}
}"#;

struct Profile(std::path::PathBuf);

impl Profile {
    fn from_json(name: &str, data: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deck-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let profile = Self(dir.join("board.json"));
        fs::write(&profile.0, data).unwrap();
        profile
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

#[test]
fn migrate_once_preserving_original_backup_and_layout() {
    let profile = Profile::from_json("upgrade", LEGACY);
    let path = &profile.0;
    let board = load_board(path).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), LEGACY);
    assert_eq!(board.version, BOARD_VERSION);
    assert_eq!(board.settings.cols, 6);
    assert_eq!(board.settings.icon_size, 68.);
    assert_eq!(board.settings.hotkey.vk, 65);
    assert_eq!(board.pages.len(), 2);
    assert_eq!(board.pages[1].id, "secondary");
    assert_eq!(board.pages[0].slots[1].id(), "site");
    let Slot::Folder(folder) = &board.pages[0].slots[0] else {
        panic!("folder lost");
    };
    assert_eq!(folder.name, "工作");
    assert_eq!(folder.size, FolderSize::Compact);
    assert_eq!(folder.items.len(), 2);
    assert_eq!(folder.items[1].id, "docs");
    assert_eq!(board.dock.len(), 2);
    assert_eq!(board.dock[0].target, folder.items[0].target);
    assert!(
        matches!(&board.dock[1].target, AppTarget::Executable { args, workdir, .. } if args == "--work" && workdir == "D:/")
    );
    save_board_with_backups(path, &board).unwrap();
    let saved = fs::read(path).unwrap();
    let reloaded = load_board(path).unwrap();
    assert_eq!(board, reloaded);
    save_board_with_backups(path, &reloaded).unwrap();
    assert_eq!(fs::read(path).unwrap(), saved);
    let dir = path.parent().unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("board.json.1.bak")).unwrap(),
        LEGACY
    );
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn explicitly_saved_card_sizes_and_grid_settings_win_over_legacy_defaults() {
    let mut data: serde_json::Value = serde_json::from_str(LEGACY).unwrap();
    data["pages"][0]["slots"][0]["size"] = "wide".into();
    data["settings"]["cols"] = 9.into();
    data["settings"]["icon_size"] = 64.into();
    let profile = Profile::from_json("legacy-cards", &data.to_string());
    let board = load_board(&profile.0).unwrap();
    assert_eq!(board.version, BOARD_VERSION);
    assert_eq!(board.settings.cols, 9);
    assert_eq!(board.settings.icon_size, 64.);
    assert_eq!(board.pages[0].slots[0].span(), (3, 2));
}

#[test]
fn an_empty_saved_layout_is_not_a_request_to_rescan_the_desktop() {
    use deck_core::store::load_existing_board;
    let profile = Profile::from_json("empty-profile", r#"{"version":2,"pages":[]}"#);
    let loaded = load_existing_board(&profile.0).unwrap().unwrap();
    assert!(loaded.pages[0].slots.is_empty());
    assert!(loaded.dock.is_empty());
    fs::remove_file(&profile.0).unwrap();
    assert!(load_existing_board(&profile.0).unwrap().is_none());
}
