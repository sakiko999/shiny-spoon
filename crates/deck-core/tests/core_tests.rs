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
        Slot::Folder(FolderItem {
            id: "f1".into(),
            name: "Wide".into(),
            size: FolderSize::Wide,
            items: vec![app("1", "A")],
        }),
        Slot::Folder(FolderItem {
            id: "f2".into(),
            name: "Med".into(),
            size: FolderSize::Medium,
            items: vec![app("2", "B")],
        }),
        Slot::Folder(FolderItem {
            id: "f3".into(),
            name: "Strip".into(),
            size: FolderSize::Strip,
            items: vec![app("3", "C")],
        }),
        Slot::App(app("a1", "Solo")),
        Slot::Folder(FolderItem {
            id: "f4".into(),
            name: "Large".into(),
            size: FolderSize::Large,
            items: vec![app("4", "D")],
        }),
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
    let from_f1 = Some(ItemLocation::FolderItem {
        page: 0,
        folder: 0,
        item: 0,
    });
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
        resolve_drag_intent(
            &l,
            &board,
            false,
            None,
            None,
            0,
            (dock0.cx() - 8.0, dock0.cy())
        ),
        DragIntent::DropToDock { index: 0 }
    );
    assert_eq!(
        resolve_drag_intent(
            &l,
            &board,
            false,
            None,
            None,
            0,
            (dock0.cx() + 8.0, dock0.cy())
        ),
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

    insert_into_folder(
        &mut board,
        ItemLocation::PageSlot { page: 0, slot: 1 },
        0,
        0,
    )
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
        Slot::Folder(FolderItem {
            id: "f1".into(),
            name: "A".into(),
            size: FolderSize::Medium,
            items: vec![app("1", "One"), app("2", "Two")],
        }),
        Slot::Folder(FolderItem {
            id: "f2".into(),
            name: "B".into(),
            size: FolderSize::Medium,
            items: vec![app("3", "Three")],
        }),
    ];
    insert_into_folder(
        &mut board,
        ItemLocation::FolderItem {
            page: 0,
            folder: 0,
            item: 0,
        },
        0,
        1,
    )
    .expect("cross-folder move succeeds");
    // f1 auto-dissolved to App("2"), f2 now has 2 items.
    assert!(matches!(&board.pages[0].slots[0], Slot::App(a) if a.id == "2"));
    assert_eq!(get_folder(&board, 0, 1).unwrap().items.len(), 2);
}

#[test]
fn dock_overflow_evicts_to_page() {
    let mut board = Board {
        dock: (0..MAX_DOCK_ITEMS)
            .map(|i| app(&format!("d{i}"), &format!("Dock {i}")))
            .collect(),
        ..Default::default()
    };
    board.pages[0].slots.push(Slot::App(app("new", "New")));

    assert!(move_to_dock(
        &mut board,
        ItemLocation::PageSlot { page: 0, slot: 0 },
        0
    ));
    assert_eq!(board.dock.len(), MAX_DOCK_ITEMS);
    assert_eq!(board.dock[0].id, "new");
    assert_eq!(board.pages[0].slots.len(), 1);
    assert_eq!(
        board.pages[0].slots[0].id(),
        format!("d{}", MAX_DOCK_ITEMS - 1)
    );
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
        assert!(
            (v.normal[2].abs() - 1.0).abs() < 1e-4,
            "normal={:?}",
            v.normal
        );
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

    let loaded = load_board(&tmp).unwrap();
    assert_eq!(loaded.background.active, BackgroundKind::FrostedGlass);
    assert_eq!(loaded.settings.ui_scale, 1.15);
    assert_eq!(loaded.settings.bg_quality, BgQuality::High);
    assert!(loaded.settings.taskbar_enabled);
    assert!(loaded.settings.taskbar_magnify);
    assert_eq!(get_folder(&loaded, 0, 0).unwrap().size, FolderSize::Wide);

    let _ = std::fs::remove_file(&tmp);

    assert_eq!(format_hotkey(HotkeySpec::default()), "Alt + Space");

    // Legacy board JSON without taskbar_* fields defaults cleanly to true.
    let legacy: Settings = serde_json::from_str("{}").expect("default settings");
    assert!(legacy.taskbar_enabled);
    assert!(legacy.taskbar_magnify);
}

#[test]
fn copy_pin_unpin_and_reorder_preserve_desktop_slots() {
    let mut board = Board::default();
    let chrome = app("chrome", "Chrome");
    board.pages[0].slots.push(Slot::App(chrome.clone()));

    assert!(pin_app_to_dock(&mut board, chrome.clone()));
    assert!(
        !pin_app_to_dock(&mut board, chrome.clone()),
        "dedups pinned app"
    );
    assert_eq!(board.dock.len(), 1);
    assert_eq!(board.pages[0].slots.len(), 1, "desktop slot preserved");

    assert!(pin_app_to_dock(&mut board, app("code", "VS Code")));
    assert!(pin_app_to_dock(&mut board, app("term", "Terminal")));
    assert!(reorder_dock_pin(&mut board, 2, 0));
    assert_eq!(board.dock[0].id, "term");
    assert_eq!(board.dock[1].id, "chrome");

    assert!(unpin_from_dock_by_key(&mut board, &chrome.dedup_key()));
    assert_eq!(board.dock.len(), 2);
    assert_eq!(
        board.pages[0].slots.len(),
        1,
        "unpin leaves desktop untouched"
    );
    assert!(!unpin_from_dock_by_key(&mut board, "nonexistent"));

    // Respects MAX_DOCK_ITEMS cap.
    for i in 0..(MAX_DOCK_ITEMS + 4) {
        let _ = pin_app_to_dock(
            &mut board,
            app(&format!("extra-{i}"), &format!("Extra {i}")),
        );
    }
    assert_eq!(board.dock.len(), MAX_DOCK_ITEMS);
}

#[test]
fn taskbar_merge_deduplicates_pinned_and_isolates_uwp_app_frame_host() {
    use deck_core::taskbar::*;

    let pinned = vec![
        AppItem {
            id: "pin-explorer".into(),
            name: "File Explorer".into(),
            target: AppTarget::ShellApp {
                aumid: "Microsoft.Windows.Explorer".into(),
            },
            icon_path: None,
            accent_hex: None,
        },
        AppItem {
            id: "pin-code".into(),
            name: "VS Code".into(),
            target: AppTarget::Executable {
                path: r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe".into(),
                args: String::new(),
                workdir: String::new(),
            },
            icon_path: None,
            accent_hex: None,
        },
        AppItem {
            id: "pin-calc".into(),
            name: "Calculator".into(),
            target: AppTarget::ShellApp {
                aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
            },
            icon_path: None,
            accent_hex: None,
        },
    ];

    let running = vec![
        // Matches pinned File Explorer via alias
        RunningWindow {
            hwnd: 101,
            title: "Downloads".into(),
            exe_path: r"C:\Windows\explorer.exe".into(),
            aumid: None,
            is_active: false,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        },
        // Two VS Code windows, second is active
        RunningWindow {
            hwnd: 201,
            title: "README.md - Visual Studio Code".into(),
            exe_path: r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe".into(),
            aumid: None,
            is_active: false,
            is_minimized: true,
            is_flashing: false,
            monitor_idx: 0,
        },
        RunningWindow {
            hwnd: 202,
            title: "taskbar.rs - Visual Studio Code".into(),
            exe_path: r"c:\users\dev\appdata\local\programs\microsoft vs code\code.exe".into(),
            aumid: None,
            is_active: true,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        },
        // UWP Calculator matched by exact AUMID (even under ApplicationFrameHost.exe!)
        RunningWindow {
            hwnd: 301,
            title: "Calculator".into(),
            exe_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
            aumid: Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()),
            is_active: false,
            is_minimized: false,
            is_flashing: true,
            monitor_idx: 0,
        },
        // Two DIFFERENT unpinned UWP apps hosted by ApplicationFrameHost.exe -> MUST NOT merge!
        RunningWindow {
            hwnd: 401,
            title: "Settings".into(),
            exe_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
            aumid: Some("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel".into()),
            is_active: false,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        },
        RunningWindow {
            hwnd: 402,
            title: "Photos".into(),
            exe_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
            aumid: None,
            is_active: false,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        },
        // Regular unpinned Win32 app
        RunningWindow {
            hwnd: 501,
            title: "Untitled - Notepad".into(),
            exe_path: r"C:\Windows\System32\notepad.exe".into(),
            aumid: None,
            is_active: false,
            is_minimized: false,
            is_flashing: false,
            monitor_idx: 0,
        },
    ];

    let prev_order = vec![r"exe:c:\windows\system32\notepad.exe".to_string()];
    let merged = merge_taskbar_entries(&pinned, &running, &prev_order);

    // 3 pinned (all matched, zero duplicates!) + 3 distinct unpinned (Notepad, Settings, Photos) = 6
    assert_eq!(merged.len(), 6);
    assert_eq!(merged[0].key, "pin-explorer");
    assert_eq!(merged[0].indicator(), RunIndicator::Running);
    assert_eq!(merged[0].windows.len(), 1);

    assert_eq!(merged[1].key, "pin-code");
    assert_eq!(merged[1].indicator(), RunIndicator::Active);
    assert_eq!(merged[1].windows.len(), 2);
    assert_eq!(merged[1].windows[0].hwnd, 202, "active window sorted first");
    assert_eq!(merged[1].tooltip_title(), "taskbar.rs - Visual Studio Code");
    assert!(merged[1].tooltip_subtitle().unwrap().contains("2 windows"));

    assert_eq!(merged[2].key, "pin-calc");
    assert_eq!(merged[2].indicator(), RunIndicator::Flashing);

    // Previously seen unpinned Notepad keeps its stable slot ahead of newly arrived UWP apps.
    assert!(!merged[3].is_pinned);
    assert_eq!(merged[3].name, "Notepad");
    assert_eq!(merged[4].windows[0].hwnd, 401);
    assert_eq!(merged[5].windows[0].hwnd, 402);
}

#[test]
fn taskbar_layout_overflow_text_scale_and_fitts_hit_testing() {
    use deck_core::layout::Typography;
    use deck_core::taskbar::*;

    for ts in [1.0f32, 1.5, 2.25] {
        let typo = Typography::from_text_scale(ts);
        assert_eq!(
            clock_font_sizes(ts),
            (typo.taskbar_date_size, typo.taskbar_clock_size)
        );
        let clock = ClockMetrics::estimated(ts, 6, 8);

        for (w, h) in [(1920.0f32, 1080.0f32), (1366.0, 768.0), (960.0, 540.0)] {
            for count in [0usize, 6, 25] {
                let pinned: Vec<AppItem> = (0..count.min(6))
                    .map(|i| app(&format!("p{i}"), &format!("Pin {i}")))
                    .collect();
                let running: Vec<RunningWindow> = (0..count.saturating_sub(6))
                    .map(|i| RunningWindow {
                        hwnd: 1000 + i as isize,
                        title: format!("Win {i}"),
                        exe_path: format!(r"C:\Apps\run{i}.exe"),
                        aumid: None,
                        is_active: i == 0,
                        is_minimized: false,
                        is_flashing: false,
                        monitor_idx: 0,
                    })
                    .collect();
                let entries = merge_taskbar_entries(&pinned, &running, &[]);
                let l = compute_taskbar_layout(w, h, ts, &entries, clock);

                assert!(
                    l.main_island.x >= TASKBAR_OUTER_MARGIN - 0.5,
                    "{w}x{h} ts={ts} n={count}"
                );
                assert!(
                    l.main_island.right() + TASKBAR_ISLAND_GAP <= l.right_island.x + 0.5,
                    "islands collided on {w}x{h} ts={ts} n={count}: main={:?} right={:?}",
                    l.main_island,
                    l.right_island
                );
                assert!(l.right_island.right() <= w - TASKBAR_OUTER_MARGIN + 0.5);
                assert!(l.main_island.bottom() < h);
                assert_eq!(l.reserved_bottom, reserved_bottom_dip(ts));

                if count == 25 && w <= 1366.0 {
                    assert!(l.overflow_btn.is_some(), "expected overflow on {w}x{h}");
                    assert!(l.visible_app_count < entries.len());
                }

                // Tooltip clears magnified icons above taskbar
                let tip = tooltip_rect(&l, l.home_btn, 180.0, 34.0, true);
                assert!(tip.bottom() <= l.main_island.y - 17.5);
                assert!(tip.x >= TASKBAR_OUTER_MARGIN && tip.right() <= w - TASKBAR_OUTER_MARGIN);

                // Context menu stays strictly above taskbar & inside monitor
                let menu_items = build_chrome_context_menu(false);
                let menu_r = context_menu_rect(&l, l.right_island.cx(), menu_items.len(), ts);
                assert!(menu_r.bottom() <= l.main_island.y - 9.5);
                assert!(
                    menu_r.x >= TASKBAR_OUTER_MARGIN && menu_r.right() <= w - TASKBAR_OUTER_MARGIN
                );

                // Fitts's Law: bottom edge below Home hits HomeButton; bottom-right corner hits ShowDesktop
                assert_eq!(
                    hit_test_taskbar(&l, &entries, (l.home_btn.cx(), h - 1.0)),
                    Some(TaskbarHit::HomeButton)
                );
                assert_eq!(
                    hit_test_taskbar(&l, &entries, (w - 1.0, h - 1.0)),
                    Some(TaskbarHit::SystemBtn(SystemButton::ShowDesktop))
                );
                // Gap between islands is click-through
                let mid_gap = (l.main_island.right() + l.right_island.x) * 0.5;
                if l.right_island.x - l.main_island.right() > 2.0 {
                    assert_eq!(
                        hit_test_taskbar(&l, &entries, (mid_gap, l.main_island.cy())),
                        None
                    );
                }

                // Input regions extend to screen bottom/right and exclude tooltip
                let regions = input_regions_dip(&l, Some(menu_r), None);
                assert_eq!(regions.len(), 3);
                assert!((regions[0].0.bottom() - h).abs() < 0.5);
                assert!((regions[1].0.right() - w).abs() < 0.5);
                assert!((regions[1].0.bottom() - h).abs() < 0.5);
            }
        }
    }
}

#[test]
fn screen_layout_zero_clipping_across_text_scales_and_taskbar_mode() {
    use deck_core::layout::ScreenLayoutOptions;
    use deck_core::taskbar::reserved_bottom_dip;

    for ts in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.25] {
        let inset = reserved_bottom_dip(ts);
        for (w, h) in [(1920.0f32, 1080.0f32), (1280.0, 720.0), (960.0, 540.0)] {
            for show_dock in [false, true] {
                for show_close_btn in [false, true] {
                    let l = ScreenLayout::compute_with_options(
                        w,
                        h,
                        ScreenLayoutOptions {
                            cols: 8,
                            rows: 4,
                            icon_size: 56.0,
                            dock_len: 6,
                            page_count: 2,
                            text_scale: ts,
                            bottom_inset: if show_dock { 0.0 } else { inset },
                            show_dock,
                            show_close_btn,
                        },
                    );
                    let bottom_floor = h - l.bottom_inset;

                    assert!(l.top_bar.bottom() < l.grid_bounds.y, "{w}x{h} ts={ts}");
                    assert!(
                        l.grid_bounds.bottom() <= l.dots_pill.y + 0.5,
                        "{w}x{h} ts={ts}"
                    );
                    assert!(
                        l.dots_pill.bottom() <= l.dock_pill.y + 0.5,
                        "{w}x{h} ts={ts}"
                    );
                    assert!(
                        l.dock_pill.bottom() <= bottom_floor + 0.5,
                        "{w}x{h} ts={ts}"
                    );
                    assert!(
                        l.drawer_rect.bottom() <= bottom_floor + 0.5,
                        "{w}x{h} ts={ts}"
                    );
                    assert!(l.drawer_rect.right() <= w, "{w}x{h} ts={ts}");

                    if show_close_btn {
                        assert!(l.close_btn.w > 0.0 && l.close_btn.right() <= w);
                    } else {
                        assert_eq!(l.close_btn.w, 0.0);
                        assert!(l.settings_btn.right() <= w);
                    }

                    // Loose tile must fit icon + gap + label height without vertical clipping
                    let tile = l.tile_rect(0);
                    assert!(
                        6.0 + l.icon_size + 4.0 + l.tile_label_h <= tile.h + 4.5,
                        "tile overflow on {w}x{h} ts={ts}: icon={} lbl={} tile_h={}",
                        l.icon_size,
                        l.tile_label_h,
                        tile.h
                    );

                    // Search tile must fit icon + title + folder subtitle (fixes old 96>90 clip!)
                    let st = l.search_tile_rect(0);
                    let sub_h = (l.typo.sub_label_size * 1.35 + 2.0).ceil();
                    assert!(
                        6.0 + l.icon_size + 5.0 + l.typo.tile_label_line_h + 3.0 + sub_h
                            <= st.h + 0.5,
                        "search tile overflow on {w}x{h} ts={ts}: st={st:?}"
                    );

                    // Folder modal clears taskbar horizon
                    let modal = l.folder_modal_rect(9);
                    assert!(modal.bottom() <= bottom_floor + 0.5, "{w}x{h} ts={ts}");
                }
            }
        }
    }

    // Dragging an app down into the taskbar zone when show_dock == false yields DropToDock!
    let mut board = Board::default();
    board.pages[0].slots.push(Slot::App(app("a1", "Alpha")));
    let l = ScreenLayout::compute_with_options(
        1920.0,
        1080.0,
        ScreenLayoutOptions {
            bottom_inset: reserved_bottom_dip(1.0),
            show_dock: false,
            show_close_btn: false,
            ..Default::default()
        },
    );
    assert_eq!(
        resolve_drag_intent(&l, &board, false, None, None, 0, (960.0, 1050.0)),
        DragIntent::DropToDock { index: 0 }
    );
}
