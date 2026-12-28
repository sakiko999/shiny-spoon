use deck_core::edit::*;
use deck_core::layout::{pack_page_slots, resolve_drag_intent, DragIntent, ScreenLayout};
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
fn layout_geometry_is_ordered_and_bounded_across_dpi_sizes() {
    for (w, h) in [(1920.0, 1080.0), (1280.0, 720.0), (960.0, 540.0)] {
        let l = ScreenLayout::compute(w, h, 8, 4, 56.0, 5, 3);
        assert!(l.top_bar.bottom() < l.grid_bounds.y, "{w}x{h}");
        assert!(l.grid_bounds.bottom() <= l.dots_pill.y, "{w}x{h}");
        assert!(l.dots_pill.bottom() <= l.dock_pill.y, "{w}x{h}");
        assert!(l.dock_pill.bottom() < h, "{w}x{h}");
        assert!(l.close_btn.right() <= w, "{w}x{h}");
        assert!(l.drawer_rect.right() < w, "{w}x{h}");
    }
}

#[test]
fn pack_page_slots_places_mixed_sizes_without_overlap() {
    let slots = vec![
        Slot::Folder(FolderItem { id: "f1".into(), name: "Wide".into(), size: FolderSize::Wide, items: vec![app("1", "A")] }),
        Slot::Folder(FolderItem { id: "f2".into(), name: "Med".into(), size: FolderSize::Medium, items: vec![app("2", "B")] }),
        Slot::Folder(FolderItem { id: "f3".into(), name: "Strip".into(), size: FolderSize::Strip, items: vec![app("3", "C")] }),
        Slot::App(app("a1", "Solo")),
        Slot::Folder(FolderItem { id: "f4".into(), name: "Large".into(), size: FolderSize::Large, items: vec![app("4", "D")] }),
    ];
    let placed = pack_page_slots(&slots, 8, 4);
    assert_eq!(placed.len(), slots.len());
    // Ensure no two placed slots overlap.
    for i in 0..placed.len() {
        for j in (i + 1)..placed.len() {
            let a = &placed[i];
            let b = &placed[j];
            let x_overlap = a.col < b.col + b.span_w && b.col < a.col + a.span_w;
            let y_overlap = a.row < b.row + b.span_h && b.row < a.row + a.span_h;
            assert!(!(x_overlap && y_overlap), "overlap between {a:?} and {b:?}");
        }
        assert!(placed[i].col + placed[i].span_w <= 8);
    }
}

#[test]
fn drag_intent_supports_expanded_cards_cross_folder_and_extract() {
    let mut board = Board::default();
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "f1".into(),
        name: "Dev".into(),
        size: FolderSize::Medium,
        items: vec![app("t1", "One"), app("t2", "Two")],
    }));
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "f2".into(),
        name: "Media".into(),
        size: FolderSize::Medium,
        items: vec![app("m1", "Music"), app("m2", "Video")],
    }));
    board.pages[0].slots.push(Slot::App(app("a1", "Alpha")));
    board.dock.push(app("d1", "DockOne"));

    let l = ScreenLayout::compute(1920.0, 1080.0, 8, 4, 56.0, board.dock.len(), 1);
    let placed = pack_page_slots(&board.pages[0].slots, 8, 4);
    let f1_card = l.card_rect(&placed[0]);
    let f2_card = l.card_rect(&placed[1]);
    let a1_icon = l.slot_icon_rect_in(l.placed_rect(&placed[2]));

    // Dragging an app from Folder 1 onto Folder 2 card inserts into Folder 2
    let from_f1 = Some(ItemLocation::FolderItem { page: 0, folder: 0, item: 0 });
    assert_eq!(
        resolve_drag_intent(&l, &board, false, from_f1, None, 0, f2_card.center_point()),
        DragIntent::InsertIntoFolder { page: 0, slot: 1 }
    );
    // Dragging an app from Folder 1 onto empty grid space extracts it
    assert!(matches!(
        resolve_drag_intent(&l, &board, false, from_f1, None, 0, (1650.0, 720.0)),
        DragIntent::ExtractFromFolder { page: 0, .. }
    ));
    // Dragging an app within its own card reorders inside that folder
    assert!(matches!(
        resolve_drag_intent(&l, &board, false, from_f1, None, 0, f1_card.center_point()),
        DragIntent::ReorderInFolder { .. }
    ));
    // Dragging a loose app onto another loose app merges into a folder
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, None, 0, a1_icon.center_point()),
        DragIntent::MergeIntoSlot { page: 0, slot: 2 }
    );
    // Dock drop works left and right of dock item center
    let dock0 = l.dock_slot_rect(0);
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, None, 0, (dock0.cx() - 8.0, dock0.cy())),
        DragIntent::DropToDock { index: 0 }
    );
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, None, 0, (dock0.cx() + 8.0, dock0.cy())),
        DragIntent::DropToDock { index: 1 }
    );
    // Folders cannot be dropped into the dock
    assert!(!matches!(
        resolve_drag_intent(&l, &board, true, None, None, 0, l.dock_pill.center_point()),
        DragIntent::DropToDock { .. }
    ));
}

#[test]
fn folder_merge_insert_extract_resize_and_auto_dissolve() {
    let mut board = Board::default();
    board.pages[0].slots = vec![
        Slot::App(app("a1", "Alpha")),
        Slot::App(app("a2", "Beta")),
        Slot::App(app("a3", "Gamma")),
    ];

    let (fp, fs) = merge_into_folder(
        &mut board,
        ItemLocation::PageSlot { page: 0, slot: 1 },
        0,
        0,
        "Productivity",
    )
    .expect("merge succeeds");
    assert_eq!((fp, fs), (0, 0));
    assert_eq!(get_folder(&board, 0, 0).unwrap().size, FolderSize::Medium);
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 2);

    assert!(cycle_folder_size(&mut board, 0, 0));
    assert_eq!(get_folder(&board, 0, 0).unwrap().size, FolderSize::Wide);

    insert_into_folder(&mut board, ItemLocation::PageSlot { page: 0, slot: 1 }, 0, 0)
        .expect("insert succeeds");
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 3);

    assert!(extract_from_folder(&mut board, 0, 0, 2, 0, 1));
    assert_eq!(get_folder(&board, 0, 0).unwrap().items.len(), 2);

    // Extracting down to 1 item dissolves back into a loose App slot.
    assert!(extract_from_folder(&mut board, 0, 0, 1, 0, 2));
    assert!(matches!(&board.pages[0].slots[0], Slot::App(a) if a.id == "a1"));
    assert_eq!(board.pages[0].slots.len(), 3);
}

#[test]
fn cross_folder_insert_moves_item_cleanly() {
    let mut board = Board::default();
    board.pages[0].slots = vec![
        Slot::Folder(FolderItem { id: "f1".into(), name: "A".into(), size: FolderSize::Medium, items: vec![app("1", "One"), app("2", "Two")] }),
        Slot::Folder(FolderItem { id: "f2".into(), name: "B".into(), size: FolderSize::Medium, items: vec![app("3", "Three")] }),
    ];
    insert_into_folder(&mut board, ItemLocation::FolderItem { page: 0, folder: 0, item: 0 }, 0, 1)
        .expect("cross-folder move succeeds");
    // f1 auto-dissolved to App("2"), f2 now has 2 items.
    assert!(matches!(&board.pages[0].slots[0], Slot::App(a) if a.id == "2"));
    assert_eq!(get_folder(&board, 0, 1).unwrap().items.len(), 2);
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
fn populate_initial_board_groups_into_multi_folder_bento_cards() {
    let mut board = Board::default();
    let discovered = vec![
        app("edge", "Microsoft Edge"),
        app("term", "Windows Terminal"),
        app("exp", "File Explorer"),
        app("note", "Notepad"),
        app("vsc", "Visual Studio Code"),
        app("spot", "Spotify"),
        app("vlc", "VLC Media Player"),
        app("obs", "OBS Studio"),
        app("disc", "Discord"),
        app("slack", "Slack"),
        app("steam", "Steam"),
        app("zzz", "Zebra Tool"),
    ];
    populate_initial_board(&mut board, discovered);
    assert_eq!(board.dock.len(), 6);
    assert!(!board.pages[0].slots.is_empty());
    assert!(board.pages[0].slots.iter().all(|s| s.is_folder()));
}

#[test]
fn search_ranks_exact_and_fuzzy_and_dedups() {
    let mut board = Board::default();
    board.dock.push(app("vsc", "Visual Studio Code"));
    board.pages[0].slots.push(Slot::App(app("vc", "VLC")));
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "dev".into(),
        name: "Development".into(),
        size: FolderSize::Medium,
        items: vec![app("wt", "Windows Terminal")],
    }));
    let catalog = vec![
        app("vsc", "Visual Studio Code"),
        app("vs", "Visual Studio 2022"),
    ];

    let r = search_apps(&board, &catalog, "vsc", 10);
    assert_eq!(r[0].item.id, "vsc");
    assert_eq!(r.iter().filter(|x| x.item.id == "vsc").count(), 1);

    let r2 = search_apps(&board, &catalog, "term", 10);
    assert_eq!(r2[0].item.id, "wt");
    assert_eq!(r2[0].folder_name.as_deref(), Some("Development"));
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
    assert_eq!(mesh.indices.len(), 6);
    for v in &mesh.vertices {
        let r = (v.pos[0] * v.pos[0] + v.pos[1] * v.pos[1] + v.pos[2] * v.pos[2]).sqrt();
        assert!((r - 1.0).abs() < 1e-4, "radius={r}");
        assert!((v.normal[2].abs() - 1.0).abs() < 1e-4, "normal={:?}", v.normal);
    }
    assert!(Mesh::parse("# empty\nv 1 2 3\n").is_err());
}

#[test]
fn atomic_save_load_and_frosted_glass_serialization() {
    let tmp = std::env::temp_dir().join(format!("smoothdeck-v2-test-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&tmp);

    let mut board = Board::default();
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "f1".into(),
        name: "Work".into(),
        size: FolderSize::Wide,
        items: vec![app("x1", "Example")],
    }));
    board.background.active = BackgroundKind::FrostedGlass;
    board.settings.ui_scale = 1.15;
    board.settings.bg_quality = BgQuality::High;
    save_board(&tmp, &board).expect("save succeeds");

    let loaded = load_board(&tmp);
    assert_eq!(loaded.background.active, BackgroundKind::FrostedGlass);
    assert_eq!(loaded.settings.ui_scale, 1.15);
    assert_eq!(loaded.settings.bg_quality, BgQuality::High);
    assert_eq!(get_folder(&loaded, 0, 0).unwrap().size, FolderSize::Wide);

    let _ = std::fs::remove_file(&tmp);

    assert_eq!(format_hotkey(HotkeySpec::default()), "Alt + Space");
}
