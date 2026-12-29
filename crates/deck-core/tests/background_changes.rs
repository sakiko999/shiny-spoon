use deck_core::assets::{change_background, BackgroundChange};
use deck_core::store::{load_board, save_board_with_backups};
use deck_core::{BackgroundKind, Board, CustomBgType};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    root: PathBuf,
    source: PathBuf,
    library: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "deck-bg-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let source = root.join("插画.PNG");
        fs::write(&source, b"synthetic image bytes").unwrap();
        let library = root.join("library");
        Self {
            root,
            source,
            library,
        }
    }
    fn import(&self) -> BackgroundChange<'_> {
        BackgroundChange::Import {
            source: &self.source,
            kind: CustomBgType::Image,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn a_copy_error_never_activates_or_persists_the_source_path() {
    let f = Fixture::new();
    fs::write(&f.library, b"existing file").unwrap();
    let mut b = Board::default();
    let before = b.clone();
    assert!(change_background(
        &mut b,
        &f.library,
        f.import(),
        |_, _| panic!(),
        |_| panic!()
    )
    .is_err());
    assert_eq!(b, before);
    assert_eq!(fs::read(&f.source).unwrap(), b"synthetic image bytes");
    assert_eq!(fs::read(&f.library).unwrap(), b"existing file");
}

#[test]
fn a_failed_preview_restores_the_previous_scene_and_discards_only_the_new_copy() {
    let f = Fixture::new();
    fs::create_dir(&f.library).unwrap();
    let prior = f.library.join("keep.png");
    fs::write(&prior, b"prior").unwrap();
    let mut board = Board::default();
    let previous = board.clone();
    let mut attempts = Vec::new();
    let error = change_background(
        &mut board,
        &f.library,
        f.import(),
        |cfg, _| {
            attempts.push(cfg.active.clone());
            if attempts.len() == 1 {
                Err("decode failure".into())
            } else {
                Ok(())
            }
        },
        |_| panic!("invalid selection was saved"),
    )
    .unwrap_err();
    assert!(error.contains("decode failure"));
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[1], previous.background.active);
    assert_eq!(board, previous);
    assert_eq!(fs::read_dir(&f.library).unwrap().count(), 1);
    assert_eq!(fs::read(prior).unwrap(), b"prior");
}

#[test]
fn save_failure_rolls_back_a_rendered_background_and_reports_an_unavailable_original() {
    let f = Fixture::new();
    let mut b = Board::default();
    let previous = b.clone();
    let mut calls = 0;
    let error = change_background(
        &mut b,
        &f.library,
        f.import(),
        |_, _| {
            calls += 1;
            if calls == 1 {
                Ok(())
            } else {
                Err("original missing".into())
            }
        },
        |candidate| {
            assert_eq!(candidate.custom_backgrounds.len(), 1);
            Err("read-only profile".into())
        },
    )
    .unwrap_err();
    assert!(error.contains("read-only profile") && error.contains("original missing"));
    assert_eq!(b, previous);
    assert_eq!(fs::read_dir(&f.library).unwrap().count(), 0);
    assert_eq!(fs::read(&f.source).unwrap(), b"synthetic image bytes");
}

#[test]
fn same_name_imports_are_independent_and_removed_library_entries_remain_recoverable() {
    let f = Fixture::new();
    let mut b = Board::default();
    let path = f.root.join("board.json");
    let save = |board: &Board| save_board_with_backups(&path, board).map_err(|e| e.to_string());
    for content in ["first", "second"] {
        fs::write(&f.source, content).unwrap();
        change_background(&mut b, &f.library, f.import(), |_, _| Ok(()), save).unwrap();
    }
    assert_eq!(b.custom_backgrounds.len(), 2);
    let first = b.custom_backgrounds[0].clone();
    let second = b.custom_backgrounds[1].clone();
    assert_eq!(first.name, "插画");
    assert_ne!(first.id, second.id);
    assert_ne!(first.path, second.path);
    assert_eq!(fs::read_to_string(&first.path).unwrap(), "first");
    assert_eq!(fs::read_to_string(&second.path).unwrap(), "second");
    let previous = b.clone();
    change_background(
        &mut b,
        &f.library,
        BackgroundChange::Remove(second.id),
        |_, _| Ok(()),
        save,
    )
    .unwrap();
    assert_eq!(load_board(&path).unwrap(), b);
    assert_eq!(
        load_board(&f.root.join("board.json.1.bak")).unwrap(),
        previous
    );
    assert_eq!(b.custom_backgrounds, vec![first]);
    assert!(matches!(
        b.background.active,
        BackgroundKind::BuiltinShader(_)
    ));
    assert_eq!(fs::read_to_string(second.path).unwrap(), "second");
}

#[test]
fn a_failed_policy_change_does_not_overwrite_user_preferences() {
    let f = Fixture::new();
    let mut b = Board::default();
    let previous = b.clone();
    let mut previews = Vec::new();
    assert!(change_background(
        &mut b,
        &f.library,
        BackgroundChange::ToggleParallax,
        |cfg, _| {
            previews.push(cfg.parallax);
            Ok(())
        },
        |_| Err("disk full".into())
    )
    .is_err());
    assert_eq!(previews, [!b.background.parallax, b.background.parallax]);
    assert_eq!(b, previous);
}

#[test]
fn wrong_media_type_empty_file_and_unknown_remove_never_change_the_board() {
    let f = Fixture::new();
    let mut b = Board::default();
    let before = b.clone();
    for edit in [
        BackgroundChange::Import {
            source: &f.source,
            kind: CustomBgType::Model3D,
        },
        BackgroundChange::Remove("missing".into()),
    ] {
        assert!(
            change_background(&mut b, &f.library, edit, |_, _| panic!(), |_| panic!()).is_err()
        );
    }
    fs::write(&f.source, []).unwrap();
    assert!(change_background(
        &mut b,
        &f.library,
        f.import(),
        |_, _| panic!(),
        |_| panic!()
    )
    .is_err());
    assert_eq!(b, before);
}

#[test]
fn removing_an_inactive_copy_does_not_restart_playback() {
    let f = Fixture::new();
    let mut b = Board::default();
    for _ in 0..2 {
        change_background(&mut b, &f.library, f.import(), |_, _| Ok(()), |_| Ok(())).unwrap();
    }
    let first = b.custom_backgrounds[0].id.clone();
    let active = b.background.clone();
    change_background(
        &mut b,
        &f.library,
        BackgroundChange::Remove(first),
        |_, _| panic!("renderer restarted"),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(b.background, active);
    assert_eq!(b.custom_backgrounds.len(), 1);
}
