use deck_core::{
    diagnostics::ProfileReport, shell::STATE_FILE_NAME, AppItem, AppTarget, Board, Slot,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::PathBuf};

struct Profile(PathBuf);
impl Profile {
    fn snapshot(&self) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
        fs::read_dir(&self.0)
            .unwrap()
            .map(Result::unwrap)
            .map(|entry| {
                let path = entry.path();
                let bytes = fs::read(&path).unwrap();
                let modified = entry.metadata().unwrap().modified().unwrap();
                (path, (bytes, modified))
            })
            .collect()
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn app(target: AppTarget) -> AppItem {
    AppItem {
        id: "DISCREET-id".into(),
        name: "李明 PrivateExample".into(),
        target,
        icon_path: Some(r"C:\PrivateExample\头像图标.ico".into()),
        accent_hex: None,
    }
}

#[test]
fn every_diagnostic_field_stays_in_the_public_schema_across_private_inputs() {
    let path = std::env::temp_dir().join(format!("DISCREET-档案-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let p = Profile(path);
    let mut board = Board::default();
    board.pages[0].id = "PrivateExample 页面".into();
    board.pages[0].slots.push(Slot::App(app(AppTarget::Url {
        url: "https://example.invalid/档案?user=李明&marker=DISCREET".into(),
    })));
    board.dock.push(app(AppTarget::Executable {
        path: r"C:\PrivateExample\程序.exe".into(),
        args: "--profile DISCREET-账户".into(),
        workdir: r"C:\PrivateExample\项目".into(),
    }));
    let valid = serde_json::to_vec(&board).unwrap();
    let invalid = b"{DISCREET-malformed";
    let newer = br#"{"version":999,"pages":"DISCREET-future"}"#;
    let journal = serde_json::to_vec(&json!({
        "taskbar_state":3,"taskbar_hidden":true,"desktop_icons_hidden":false,
        "desktop_icons_were_visible":true,"taskbar_visibility":{"DISCREET-屏幕":false}
    }))
    .unwrap();
    for file in [
        "board.json.1.bak",
        "board.json.unsaved.1",
        "board.json.unsaved.17",
    ] {
        fs::write(p.0.join(file), &valid).unwrap();
    }
    fs::write(p.0.join("board.json.2.bak"), invalid).unwrap();
    fs::write(p.0.join("board.json.3.bak"), newer).unwrap();

    let mut inspected = 0;
    for (contents, primary, action, slot) in [
        (valid.as_slice(), "valid", "none", None),
        (invalid.as_slice(), "invalid", "recover_layout", Some(1)),
        (newer.as_slice(), "newer", "upgrade_required", None),
    ] {
        fs::write(p.0.join("board.json"), contents).unwrap();
        for record in [None, Some(journal.as_slice()), Some(invalid.as_slice())] {
            let path = p.0.join(STATE_FILE_NAME);
            if let Some(bytes) = record {
                fs::write(&path, bytes).unwrap();
            } else if path.try_exists().unwrap() {
                fs::remove_file(&path).unwrap();
            }
            for running in [false, true] {
                let before = p.snapshot();
                let report = ProfileReport::inspect(&p.0, running);
                let raw = report.json();
                for marker in [
                    "PrivateExample",
                    "DISCREET",
                    "屏幕",
                    "账户",
                    "李明",
                    "example.invalid",
                    "图标",
                ] {
                    assert!(!raw.contains(marker));
                }
                let shell = match record {
                    None => "clear",
                    Some(bytes) if bytes == invalid => "invalid",
                    _ if running => "in_use",
                    _ => "pending_restore",
                };
                let parsed: Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(
                    parsed,
                    json!({
                        "schema":1,"version":env!("CARGO_PKG_VERSION"),"instance_running":running,
                        "layout":{"primary":primary,"backups":["valid","invalid","newer"],
                                   "unsaved":2,"action":action,"recover_from":slot},
                        "shell":shell,"ok":false
                    })
                );
                assert!(!report.ok());
                assert_eq!(before, p.snapshot());
                inspected += 1;
            }
        }
    }
    assert_eq!(inspected, 18);
}
