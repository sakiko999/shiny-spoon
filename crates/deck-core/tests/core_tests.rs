use deck_core::edit::*;
use deck_core::layout::{resolve_drag_intent, DragIntent, ScreenLayout};
use deck_core::model::*;
use deck_core::obj::Mesh;
use deck_core::search::search_apps;
use deck_core::store::{format_hotkey, load_board, save_board};

fn app(id: &str, name: &str) -> AppItem {
    AppItem {
        id: id.into(),
        name: name.into(),
        target: AppTarget::Executable {
            path: format!(r"C:\Apps\{id}.exe"),
            args: String::new(),
            workdir: String::new(),
        },
        icon_path: None,
        accent_hex: None,
    }
}

#[test]
fn layout_geometry_is_ordered_and_bounded() {
    let l = ScreenLayout::compute(1920.0, 1080.0, 6, 4, 68.0, 5, 3);
    assert!(l.search_pill.y < l.grid_bounds.y);
    assert!(l.grid_bounds.bottom() <= l.dots_pill.y);
    assert!(l.dots_pill.bottom() <= l.dock_pill.y);
    assert!(l.dock_pill.bottom() < 1080.0);
    assert!(l.drawer_rect.right() < 1920.0);

    let s0 = l.slot_rect(0);
    let s1 = l.slot_rect(1);
    let s6 = l.slot_rect(6);
    assert!(s1.x > s0.x);
    assert!((s6.y - s0.y - l.cell_h).abs() < 0.01);
}

#[test]
fn drag_intent_merge_insert_dock_and_edge_flip() {
    let mut board = Board::default();
    board.pages[0].slots.push(Slot::App(app("a1", "Alpha")));
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "f1".into(),
        name: "Tools".into(),
        items: vec![app("t1", "One"), app("t2", "Two")],
    }));
    board.dock.push(app("d1", "DockOne"));

    let l = ScreenLayout::compute(1920.0, 1080.0, 6, 4, 68.0, board.dock.len(), 1);
    let icon0 = l.slot_icon_rect(0);
    let icon1 = l.slot_icon_rect(1);

    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, 0, icon0.center_point()),
        DragIntent::MergeIntoSlot { page: 0, slot: 0 }
    );
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, 0, icon1.center_point()),
        DragIntent::InsertIntoFolder { page: 0, slot: 1 }
    );
    let dock0 = l.dock_slot_rect(0);
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, 0, (dock0.cx() - 8.0, dock0.cy())),
        DragIntent::DropToDock { index: 0 }
    );
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, 0, (dock0.cx() + 8.0, dock0.cy())),
        DragIntent::DropToDock { index: 1 }
    );
    // Folders cannot be dropped into the dock
    assert!(!matches!(
        resolve_drag_intent(&l, &board, true, None, 0, l.dock_pill.center_point()),
        DragIntent::DropToDock { .. }
    ));
    // Edge flip on right edge
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, 0, (1910.0, 300.0)),
        DragIntent::EdgePageFlip { dir: 1 }
    );
    // Dragging out of open folder extracts it
    assert!(matches!(
        resolve_drag_intent(&l, &board, false, Some((0, 1)), 0, (100.0, 100.0)),
        DragIntent::ExtractFromFolder { page: 0, .. }
    ));
}

#[test]
fn folder_merge_insert_extract_and_auto_dissolve() {
    let mut board = Board::default();
    board.pages[0].slots = vec![
        Slot::App(app("a1", "Alpha")),
        Slot::App(app("a2", "Beta")),
        Slot::App(app("a3", "Gamma")),
    ];

    // Merge a2 into a1
    let (fp, fs) = merge_into_folder(
        &mut board,
        ItemLocation::PageSlot { page: 0, slot: 1 },
        0,
        0,
        "Productivity",
    )
    .expect("merge succeeds");
    assert_eq!((fp, fs), (0, 0));
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 2);

    // Insert a3 into folder
    insert_into_folder(&mut board, ItemLocation::PageSlot { page: 0, slot: 1 }, 0, 0)
        .expect("insert succeeds");
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 3);

    // Extract one item -> 2 remain in folder
    assert!(extract_from_folder(&mut board, 0, 0, 2, 0, 1));
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 2);
    assert_eq!(board.pages[0].slots.len(), 2);

    // Extract another -> folder auto-dissolves to single App slot!
    assert!(extract_from_folder(&mut board, 0, 0, 1, 0, 2));
    assert!(matches!(&board.pages[0].slots[0], Slot::App(a) if a.id == "a1"));
    assert_eq!(board.pages[0].slots.len(), 3);
}

#[test]
fn dock_overflow_evicts_to_page() {
    let mut board = Board::default();
    board.dock = (0..MAX_DOCK_ITEMS).map(|i| app(&format!("d{i}"), &format!("Dock {i}"))).collect();
    board.pages[0].slots.push(Slot::App(app("new", "New")));

    assert!(move_to_dock(&mut board, ItemLocation::PageSlot { page: 0, slot: 0 }, 0));
    assert_eq!(board.dock.len(), MAX_DOCK_ITEMS);
    assert_eq!(board.dock[0].id, "new");
    assert_eq!(board.pages[0].slots.len(), 1);
    assert_eq!(board.pages[0].slots[0].id(), "d7");
}

#[test]
fn move_slot_overflow_cascades_across_pages() {
    let mut board = Board::default();
    board.settings.cols = 4;
    board.settings.rows = 3; // cap = 12
    board.pages[0].slots = (0..12).map(|i| Slot::App(app(&format!("p{i}"), &format!("App {i}")))).collect();
    board.pages.push(Page {
        id: "page-2".into(),
        slots: vec![Slot::App(app("q0", "Q0"))],
    });

    assert!(move_slot(&mut board, 1, 0, 0, 0));
    assert_eq!(board.pages[0].slots.len(), 12);
    assert_eq!(board.pages[0].slots[0].id(), "q0");
    assert_eq!(board.pages[1].slots.len(), 1);
    assert_eq!(board.pages[1].slots[0].id(), "p11");
}

#[test]
fn search_ranks_exact_and_fuzzy_and_dedups() {
    let mut board = Board::default();
    board.dock.push(app("vsc", "Visual Studio Code"));
    board.pages[0].slots.push(Slot::App(app("vc", "VLC")));
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "dev".into(),
        name: "Development".into(),
        items: vec![app("wt", "Windows Terminal")],
    }));
    let catalog = vec![
        app("vsc", "Visual Studio Code"), // duplicate of dock
        app("vs", "Visual Studio 2022"),
    ];

    let r = search_apps(&board, &catalog, "vsc", 10);
    assert_eq!(r[0].item.id, "vsc");
    // No duplicates
    assert_eq!(r.iter().filter(|x| x.item.id == "vsc").count(), 1);

    let r2 = search_apps(&board, &catalog, "term", 10);
    assert_eq!(r2[0].item.id, "wt");
    assert_eq!(r2[0].folder_name.as_deref(), Some("Development"));
}

#[test]
fn populate_initial_board_puts_popular_apps_in_dock() {
    let mut board = Board::default();
    let discovered = vec![
        app("calc", "Calculator"),
        app("edge", "Microsoft Edge"),
        app("term", "Windows Terminal"),
        app("exp", "File Explorer"),
        app("note", "Notepad"),
        app("vsc", "Visual Studio Code"),
        app("spot", "Spotify"),
        app("zzz", "Zebra Tool"),
    ];
    populate_initial_board(&mut board, discovered);
    assert_eq!(board.dock.len(), 6);
    assert_eq!(board.pages[0].slots.len(), 2);
}

#[test]
fn obj_parser_triangulates_quad_computes_normals_and_normalizes() {
    let src = r#"
        # simple quad in XY plane at z=2
        v 0 0 2
        v 4 0 2
        v 4 4 2
        v 0 4 2
        f 1 2 3 4
    "#;
    let mesh = Mesh::parse(src).expect("valid quad");
    assert_eq!(mesh.vertices.len(), 4);
    assert_eq!(mesh.indices.len(), 6); // 2 triangles from quad fan
    for v in &mesh.vertices {
        // Centered at origin, radius normalized to <= 1.0
        let r = (v.pos[0] * v.pos[0] + v.pos[1] * v.pos[1] + v.pos[2] * v.pos[2]).sqrt();
        assert!((r - 1.0).abs() < 1e-4, "radius={r}");
        assert!((v.normal[2].abs() - 1.0).abs() < 1e-4, "normal={:?}", v.normal);
    }
    assert!(Mesh::parse("# empty\nv 1 2 3\n").is_err());
}

#[test]
fn atomic_save_load_and_hotkey_formatting() {
    let tmp = std::env::temp_dir().join(format!("smoothdeck-test-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&tmp);

    let mut board = Board::default();
    board.pages[0].slots.push(Slot::App(app("x1", "Example")));
    board.background.active = BackgroundKind::BuiltinShader(BuiltinPreset::CyberGrid3D);
    save_board(&tmp, &board).expect("save succeeds");

    let loaded = load_board(&tmp);
    assert_eq!(loaded.pages[0].slots.len(), 1);
    assert_eq!(loaded.background.active, BackgroundKind::BuiltinShader(BuiltinPreset::CyberGrid3D));

    let _ = std::fs::remove_file(&tmp);

    assert_eq!(format_hotkey(HotkeySpec::default()), "Alt + Space");
    assert_eq!(
        format_hotkey(HotkeySpec {
            modifiers: MOD_WIN | MOD_SHIFT,
            vk: VK_SPACE,
        }),
        "Win + Shift + Space"
    );
}
