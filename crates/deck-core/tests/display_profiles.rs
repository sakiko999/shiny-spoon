use deck_core::display::DisplayViews;
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, Page, Slot};
use std::{fs, path::PathBuf};

fn tile(name: &str) -> Slot {
    Slot::App(AppItem {
        id: "repeated".into(),
        name: name.into(),
        target: AppTarget::ShellApp { aumid: name.into() },
        icon_path: None,
        accent_hex: None,
    })
}

fn names(board: &Board) -> Vec<String> {
    board
        .pages
        .iter()
        .flat_map(|p| &p.slots)
        .map(|s| match s {
            Slot::App(a) => a.name.clone(),
            Slot::Folder(f) => f.name.clone(),
        })
        .collect()
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(key: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("smoothdeck-displays-{}-{key}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root.join("views.json"))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}

const A: &str = "display-1111111111111111";
const B: &str = "display-2222222222222222";

#[test]
fn switching_views_retains_new_items_edits_and_real_deletions() {
    let file = Scratch::new("switch");
    let mut profile = DisplayViews::open(&file.0).unwrap();
    let mut b = Board::default();
    b.pages[0].slots = vec![tile("private-A"), tile("remove")];
    b.pages.push(Page {
        id: "two".into(),
        slots: vec![tile("private-B")],
    });
    b.settings.cols = 5;
    b.settings.ui_scale = 1.25;
    profile.remember(A, &b, 1).unwrap();
    let initial = b.clone();
    assert_eq!(profile.restore(B, &mut b), None);
    assert_eq!(b, initial);

    b.pages[0].slots.remove(1);
    b.pages.swap(0, 1);
    b.pages[0].slots.push(tile("new"));
    b.settings.cols = 8;
    b.settings.ui_scale = 0.9;
    b.settings.taskbar_enabled = false;
    if let Slot::App(a) = &mut b.pages[1].slots[0] {
        a.name = "renamed".into();
    }
    profile.remember(B, &b, 0).unwrap();
    let mut profile = DisplayViews::open(&file.0).unwrap();
    assert_eq!(profile.restore(A, &mut b), Some(1));
    assert_eq!(names(&b), ["renamed", "private-B", "new"]);
    assert_eq!((b.settings.cols, b.settings.ui_scale), (5, 1.25));
    assert!(!b.settings.taskbar_enabled);
    profile.remember(A, &b, 1).unwrap();
    assert_eq!(profile.restore(B, &mut b), Some(0));
    assert_eq!(names(&b), ["private-B", "new", "renamed"]);
    assert_eq!((b.settings.cols, b.settings.ui_scale), (8, 0.9));
    let raw = fs::read_to_string(&file.0).unwrap();
    assert!(!raw.contains("private-"));
    assert!(!raw.contains("renamed"));
}

#[test]
fn same_display_restart_never_reverts_an_external_layout_restore() {
    let file = Scratch::new("restart");
    let mut profile = DisplayViews::open(&file.0).unwrap();
    let mut b = Board::default();
    b.pages[0].slots = vec![tile("a"), tile("b")];
    b.pages.push(Page::new("more"));
    profile.remember(A, &b, 1).unwrap();
    b.pages[0].slots.swap(0, 1);
    b.settings.cols = 6;
    let initial = b.clone();
    let profile = DisplayViews::open(&file.0).unwrap();
    assert_eq!(profile.resume(A, &mut b), Some(1));
    assert_eq!(b, initial);
}

#[test]
fn duplicate_ids_overflow_and_live_folder_contents_never_lose_a_slot() {
    let file = Scratch::new("overflow");
    let mut profile = DisplayViews::open(&file.0).unwrap();
    let mut b = Board::default();
    b.settings.cols = 4;
    b.settings.rows = 3;
    b.pages[0].slots = vec![
        tile("a"),
        tile("a"),
        Slot::Folder(FolderItem {
            id: "F".into(),
            name: "old".into(),
            size: FolderSize::Medium,
            items: vec![],
        }),
    ];
    profile.remember(A, &b, 0).unwrap();
    b.settings.cols = 12;
    if let Slot::Folder(f) = &mut b.pages[0].slots[2] {
        f.name = "current".into();
        f.size = FolderSize::Large;
    }
    b.pages[0]
        .slots
        .extend((0..32).map(|i| tile(&i.to_string())));
    b.pages[0].slots.swap(0, 2);
    let mut original = names(&b);
    original.sort();
    profile.remember(B, &b, 0).unwrap();
    for _ in 0..5 {
        assert_eq!(profile.restore(A, &mut b), Some(0));
        let mut after = names(&b);
        after.sort();
        assert_eq!(original, after);
        for page in &b.pages {
            assert_eq!(
                deck_core::layout::pack_page_slots(&page.slots, 4, 3).len(),
                page.slots.len()
            );
        }
        profile.restore(B, &mut b).unwrap();
    }
}

#[test]
fn unsupported_corrupt_and_replaced_state_is_never_overwritten() {
    let file = Scratch::new("errors");
    let mut p = DisplayViews::open(&file.0).unwrap();
    let b = Board::default();
    assert!(p.remember("", &b, 0).is_err());
    assert!(!file.0.exists());
    p.remember(A, &b, 0).unwrap();
    for data in [
        r#"{"version":2,"active":null,"views":[]}"#,
        "bad",
        &" ".repeat(2 * 1024 * 1024),
    ] {
        fs::write(&file.0, data).unwrap();
        assert!(DisplayViews::open(&file.0).is_err());
        assert!(p.remember(B, &b, 0).is_err());
        assert_eq!(fs::read_to_string(&file.0).unwrap(), data);
    }
}
