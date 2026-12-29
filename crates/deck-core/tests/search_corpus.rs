use deck_core::search::{search_apps, SearchResult};
use deck_core::{AppItem, AppTarget, Board, FolderItem, FolderSize, ItemLocation, Slot};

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

fn ids(results: &[SearchResult]) -> Vec<&str> {
    results.iter().map(|r| r.item.id.as_str()).collect()
}

#[test]
fn exact_and_prefix_beat_word_substring_and_subsequence_in_both_scripts() {
    for (query, exact, prefix, word, substring, fuzzy) in [
        (
            "  NOte ",
            "Note",
            "Notebook",
            "My Note",
            "OneNote",
            "North Tree",
        ),
        (
            "\u{3000}笔记\t",
            "笔记",
            "笔记本",
            "我的 笔记",
            "云笔记",
            "笔和记",
        ),
    ] {
        let mut board = Board::default();
        board.dock.push(app("fuzzy", fuzzy));
        board.pages[0].slots.push(Slot::App(app("word", word)));
        let catalog = [
            app("substring", substring),
            app("prefix", prefix),
            app("exact", exact),
            app("unrelated", "照片 Photos"),
        ];
        let results = search_apps(&board, &catalog, query, 10);
        assert_eq!(
            ids(&results),
            ["exact", "prefix", "word", "substring", "fuzzy"],
            "{query}"
        );
        assert_eq!(search_apps(&board, &catalog, query, 2), results[..2]);
    }
}

#[test]
fn copies_of_one_target_keep_dock_location_and_distinct_arguments_survive() {
    let mut board = Board::default();
    let dock = app("pin", "Terminal 终端");
    let mut page = dock.clone();
    page.id = "page-copy".into();
    let mut catalog = page.clone();
    catalog.id = "discovered".into();
    if let AppTarget::Executable { path, .. } = &mut catalog.target {
        *path = path.to_uppercase();
    }
    let mut profile = catalog.clone();
    profile.id = "profile".into();
    if let AppTarget::Executable { args, .. } = &mut profile.target {
        *args = "--profile Work".into();
    }
    board.dock.push(dock);
    board.pages[0].slots.push(Slot::App(page));
    let catalog = [catalog, profile];
    for query in ["TERMINAL", "终端"] {
        let results = search_apps(&board, &catalog, query, 2);
        assert_eq!(ids(&results), ["pin", "profile"]);
        assert_eq!(results[0].location, Some(ItemLocation::Dock { index: 0 }));
        assert_eq!(results[1].location, None);
    }
}

#[test]
fn folder_name_match_is_a_fallback_and_preserves_navigation() {
    let mut board = Board::default();
    board.pages[0].slots.push(Slot::Folder(FolderItem {
        id: "work".into(),
        name: "办公 Office".into(),
        size: FolderSize::Medium,
        items: vec![app("writer", "Writer"), app("calc", "Calc")],
    }));
    let results = search_apps(&board, &[app("exact", "办公")], "办公", 10);
    assert_eq!(ids(&results), ["exact", "calc", "writer"]);
    for (result, index) in results[1..].iter().zip([1, 0]) {
        assert_eq!(result.folder_name.as_deref(), Some("办公 Office"));
        assert_eq!(
            result.location,
            Some(ItemLocation::FolderItem {
                page: 0,
                folder: 0,
                item: index
            })
        );
    }
}

#[test]
fn empty_query_and_zero_limit_return_no_results() {
    let mut board = Board::default();
    board.dock.push(app("dock", "终端 Terminal"));
    let catalog = [app("editor", "Editor 编辑器")];
    for query in ["", "  \t\r\n\u{3000}", "zzzzzz"] {
        assert!(search_apps(&board, &catalog, query, 5).is_empty());
    }
    assert!(search_apps(&board, &catalog, "终端", 0).is_empty());
}

#[test]
fn best_alias_wins_before_results_are_limited() {
    let mut board = Board::default();
    let dock = app("pin", "Visual Studio Code");
    let mut alias = dock.clone();
    alias.id = "installed".into();
    alias.name = "Code".into();
    board.dock.push(dock);

    let catalog = [app("similar", "Code Editor"), alias];
    let results = search_apps(&board, &catalog, "Code", 1);
    assert_eq!(ids(&results), ["installed"]);
    assert_eq!(
        ids(&search_apps(&board, &catalog, "Code", 10)),
        ["installed", "similar"]
    );
}

#[test]
fn scoring_does_not_penalize_utf8_width_or_promote_long_subsequences_over_exact() {
    use deck_core::search::fuzzy_score;
    assert_eq!(fuzzy_score("记", "记事本"), fuzzy_score("n", "new"));
    assert_eq!(fuzzy_score("记", "日记本"), fuzzy_score("e", "new"));

    let long = "a".repeat(60);
    let mut board = Board::default();
    board
        .dock
        .push(app("fuzzy", &format!("aa-b{}", &long[2..])));
    let catalog = [app("exact", &long)];
    assert_eq!(ids(&search_apps(&board, &catalog, &long, 1)), ["exact"]);
}
