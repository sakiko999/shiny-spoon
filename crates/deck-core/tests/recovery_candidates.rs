use deck_core::{diagnostics::ProfileReport, store::restore_board_backup};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

struct Case(PathBuf);

impl Case {
    fn new(index: usize) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "smoothdeck-candidates-{}-{index}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn put(&self, file: &str, state: &str) {
        let path = self.0.join(file);
        match state {
            "missing" => (),
            "unreadable" => fs::create_dir(path).unwrap(),
            "invalid" => fs::write(path, b"{broken").unwrap(),
            "newer" => fs::write(path, br#"{"version":999,"pages":"future"}"#).unwrap(),
            "legacy" | "valid" => {
                let version = if state == "legacy" { 1 } else { 2 };
                let bytes =
                    format!(" {{ \"version\":{version}, \"pages\":[{{\"id\":\"{file}\"}}] }}\n");
                fs::write(path, bytes).unwrap();
            }
            _ => unreachable!(),
        }
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn snapshot(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let contents = entry
                .file_type()
                .unwrap()
                .is_file()
                .then(|| fs::read(entry.path()).unwrap());
            (name, contents)
        })
        .collect()
}

#[test]
fn diagnostics_and_restore_agree_on_every_ordering_of_three_backup_states() {
    const STATES: [&str; 6] = [
        "missing",
        "invalid",
        "newer",
        "valid",
        "legacy",
        "unreadable",
    ];
    let mut cases = 0;
    for primary in ["missing", "invalid"] {
        for a in STATES {
            for b in STATES {
                for c in STATES {
                    let case = Case::new(cases);
                    let backups = [a, b, c];
                    let label = format!("{primary} with {backups:?}");
                    case.put("board.json", primary);
                    let mut expected = None;
                    let mut accessible = true;
                    for (i, state) in backups.into_iter().enumerate() {
                        case.put(&format!("board.json.{}.bak", i + 1), state);
                        match state {
                            "unreadable" => accessible = false,
                            "valid" | "legacy" if accessible && expected.is_none() => {
                                expected = Some(i + 1)
                            }
                            _ => (),
                        }
                    }
                    let mut files = snapshot(&case.0);
                    let first_run = files.is_empty();
                    let report = ProfileReport::inspect(&case.0, false);
                    let result: Value = serde_json::from_str(&report.json()).unwrap();
                    assert_eq!(report.ok(), first_run, "{label}");
                    let action = if first_run {
                        "first_run"
                    } else if expected.is_some() {
                        "recover_layout"
                    } else {
                        "inspect_manually"
                    };
                    assert_eq!(
                        result["layout"],
                        json!({
                            "primary": primary, "backups": backups, "unsaved": 0,
                            "action": action, "recover_from": expected
                        }),
                        "{label}"
                    );
                    assert_eq!(files, snapshot(&case.0), "{label}");
                    let path = case.0.join("board.json");
                    let actual = restore_board_backup(&path);
                    if let Some(slot) = expected {
                        let name = format!("board.json.{slot}.bak");
                        assert_eq!(actual.unwrap(), case.0.join(&name), "{label}");
                        if let Some(damaged) =
                            files.insert("board.json".into(), files[&name].clone())
                        {
                            files.insert("board.json.damaged.1".into(), damaged);
                        }
                        assert!(restore_board_backup(&path).is_err(), "{label}");
                    } else {
                        assert!(actual.is_err(), "{label}");
                    }
                    assert_eq!(files, snapshot(&case.0), "{label}");
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 432);
}
