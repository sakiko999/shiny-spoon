use deck_core::edit::{pin_app_to_dock, unpin_from_dock_by_key};
use deck_core::search::search_apps;
use deck_core::{AppItem, AppTarget, Board};
use std::collections::HashSet;

fn exe(path: &str, args: &str, workdir: &str) -> AppTarget {
    AppTarget::Executable {
        path: path.into(),
        args: args.into(),
        workdir: workdir.into(),
    }
}

fn web(url: &str) -> AppTarget {
    AppTarget::Url { url: url.into() }
}

fn item(id: &str, target: AppTarget) -> AppItem {
    AppItem {
        id: id.into(),
        name: "Work".into(),
        target,
        icon_path: None,
        accent_hex: None,
    }
}

#[test]
fn equivalent_windows_targets_and_web_origins_still_collapse() {
    for (first, alias) in [
        (
            exe("C:/Apps/Edit.exe", "Open", "d:/B"),
            exe(r"c:\apps\EDIT.exe", "Open", r"D:\b"),
        ),
        (
            AppTarget::FolderPath {
                path: "D:/Photos".into(),
            },
            AppTarget::FolderPath {
                path: r"d:\PHOTOS".into(),
            },
        ),
        (
            AppTarget::ShellApp {
                aumid: "Suite.App!Main".into(),
            },
            AppTarget::ShellApp {
                aumid: "SUITE.APP!MAIN".into(),
            },
        ),
        (
            web(" https://EXAMPLE.org/Docs?q=One "),
            web("HTTPS://example.ORG/Docs?q=One"),
        ),
        (
            web("https://EXAMPLE.org?q=One"),
            web("https://example.ORG?q=One"),
        ),
    ] {
        assert_eq!(first.dedup_key(), alias.dedup_key(), "{first:?}");
        let mut board = Board::default();
        assert!(pin_app_to_dock(&mut board, item("a", first)));
        assert!(!pin_app_to_dock(&mut board, item("b", alias)));
    }
}

#[test]
fn distinct_launch_parameters_and_web_resources_survive_search_and_pinning() {
    let targets = [
        exe("edit.exe", "--profile Work", "D:/one"),
        exe("edit.exe", "--profile work", "D:/one"),
        exe("edit.exe", "--profile Work", "D:/two"),
        exe("edit.exe", "--profile Work", ""),
        exe("edit.exe", "a|b", "C:/d"),
        exe("edit.exe", "a", "C:/d"),
        web("https://example.org/Docs?q=One#Top"),
        web("https://example.org/docs?q=One#Top"),
        web("https://example.org/Docs?q=one#Top"),
        web("https://example.org/Docs?q=One#top"),
        web("suite:Action"),
        web("suite:action"),
    ];
    let apps: Vec<_> = targets
        .into_iter()
        .enumerate()
        .map(|(i, t)| item(&i.to_string(), t))
        .collect();
    let mut board = Board::default();
    assert_eq!(search_apps(&board, &apps, "work", 20).len(), apps.len());
    for app in &apps {
        assert!(pin_app_to_dock(&mut board, app.clone()), "{}", app.id);
    }
    let results = search_apps(&board, &apps, "work", 20);
    assert_eq!(results.len(), apps.len());
    assert_eq!(
        results
            .iter()
            .map(|r| &r.item.target)
            .collect::<HashSet<_>>(),
        apps.iter().map(|a| &a.target).collect()
    );
    for app in apps.iter().rev() {
        assert!(unpin_from_dock_by_key(&mut board, &app.dedup_key()));
        assert!(!board.dock.contains(app));
    }
}

#[test]
fn ambiguous_legacy_ids_cannot_remove_a_different_target() {
    let mut board = Board {
        dock: vec![
            item("same", web("https://example.org/A")),
            item("same", web("https://example.org/a")),
        ],
        ..Default::default()
    };
    let before = board.clone();
    assert!(!unpin_from_dock_by_key(&mut board, "same"));
    assert_eq!(board, before);
    assert!(unpin_from_dock_by_key(
        &mut board,
        &before.dock[1].dedup_key()
    ));
    assert_eq!(board.dock, before.dock[..1]);
}
