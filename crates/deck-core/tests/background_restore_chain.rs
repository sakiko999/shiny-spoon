use deck_core::{
    assets::{change_background, BackgroundChange},
    diagnostics::ProfileReport,
    store::{load_board, restore_board_backup, BoardFile},
    Board, CustomBgType,
};
use serde_json::Value;
use std::{fs, path::PathBuf};

struct Profile(PathBuf);
impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn recovered_layout_keeps_both_private_copies_after_removal_and_an_external_conflict() {
    let path = std::env::temp_dir().join(format!("deck-assets-restore-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let root = Profile(path);
    let primary = root.0.join("board.json");
    let source = root.0.join("背景.png");
    let library = root.0.join("backgrounds");
    let (mut file, initial) = BoardFile::open(&primary).unwrap();
    assert!(initial.is_none());
    let mut board = Board::default();
    file.save(&board).unwrap();

    let import = || BackgroundChange::Import {
        source: &source,
        kind: CustomBgType::Image,
    };
    let data: [&[u8]; 2] = [b"first image bytes", b"second image bytes"];
    for bytes in data {
        fs::write(&source, bytes).unwrap();
        change_background(
            &mut board,
            &library,
            import(),
            |cfg, _| {
                assert!(cfg.active.custom_id().is_some());
                Ok(())
            },
            |candidate| file.save(candidate).map_err(|e| e.to_string()),
        )
        .unwrap();
    }
    let expected = board.clone();
    let history = fs::read(&primary).unwrap();
    let a = &expected.custom_backgrounds[0];
    let b = &expected.custom_backgrounds[1];
    assert_ne!(a.id, b.id);
    assert_ne!(a.path, b.path);
    for item in [a, b] {
        change_background(
            &mut board,
            &library,
            BackgroundChange::Remove(item.id.clone()),
            |_, _| Ok(()),
            |candidate| file.save(candidate).map_err(|e| e.to_string()),
        )
        .unwrap();
    }
    assert!(board.custom_backgrounds.is_empty());
    assert_eq!(fs::read(root.0.join("board.json.2.bak")).unwrap(), history);
    let before = board.clone();
    let mut external = board.clone();
    external.pages[0].id = "external writer".into();
    fs::write(&primary, serde_json::to_vec(&external).unwrap()).unwrap();
    fs::write(&source, b"rejected import").unwrap();
    let mut previews = vec![];
    assert!(change_background(
        &mut board,
        &library,
        import(),
        |cfg, _| {
            previews.push(cfg.clone());
            Ok(())
        },
        |candidate| file.save(candidate).map_err(|e| e.to_string())
    )
    .is_err());
    assert_eq!(previews.len(), 2);
    assert_eq!(previews[1], before.background);
    assert_eq!(board, before);
    assert_eq!(load_board(&primary).unwrap(), external);
    assert_eq!(fs::read_dir(&library).unwrap().count(), 2);
    fs::remove_file(&source).unwrap();
    fs::write(&primary, b"{bad").unwrap();
    fs::write(root.0.join("board.json.1.bak"), b"{bad snapshot").unwrap();
    let report: Value =
        serde_json::from_str(&ProfileReport::inspect(&root.0, false).json()).unwrap();
    assert_eq!(report["layout"]["recover_from"], 2);
    assert_eq!(
        restore_board_backup(&primary).unwrap(),
        root.0.join("board.json.2.bak")
    );
    assert_eq!(fs::read(&primary).unwrap(), history);
    let fresh = load_board(&primary).unwrap();
    assert_eq!(fresh, expected);
    assert_eq!(fresh.background.active.custom_id(), Some(b.id.as_str()));
    for (entry, bytes) in fresh.custom_backgrounds.iter().zip(data) {
        let stored = PathBuf::from(&entry.path);
        assert_eq!(stored.parent(), Some(library.as_path()));
        assert_eq!(fs::read(stored).unwrap(), bytes);
    }
}
