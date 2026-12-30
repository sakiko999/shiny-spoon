use deck_core::workspace::{
    keep, restore, Bounds, Display, Inventory, Outcome, Window, WindowHost, WindowState, Workspace,
};
use std::{fs, io, path::PathBuf};

struct Host {
    path: PathBuf,
    inventory: Inventory,
    moves: Vec<String>,
    deny: Vec<usize>,
    resize: Option<usize>,
    crash: Option<usize>,
}
fn test_workspace() -> Workspace {
    Workspace::parse(
        br#"{"version":1,"name":"Pair","placements":[
      {"process":"one.exe","display":"primary","frame":[0,0,5000,10000]},
      {"process":"two.exe","display":"primary","frame":[5000,0,10000,10000]}]}"#,
    )
    .unwrap()
}
fn host(name: &str) -> Host {
    let root = std::env::temp_dir().join(format!("deck-workspace-{}-{name}", std::process::id()));
    fs::create_dir(&root).unwrap();
    Host {
        path: root.join("undo.json"),
        inventory: Inventory {
            version: 1,
            displays: vec![
                Display {
                    id: "display-1111111111111111".into(),
                    primary: true,
                    work: Bounds(0, 0, 1920, 1040),
                },
                Display {
                    id: "display-2222222222222222".into(),
                    primary: false,
                    work: Bounds(-1440, 50, 0, 900),
                },
            ],
            windows: vec![
                Window {
                    id: "window-1111111111111111".into(),
                    process: "one.exe".into(),
                    state: WindowState::Normal,
                    bounds: Bounds(-1100, 220, -50, 900),
                },
                Window {
                    id: "window-2222222222222222".into(),
                    process: "two.exe".into(),
                    state: WindowState::Normal,
                    bounds: Bounds(200, 180, 1300, 940),
                },
            ],
        },
        moves: vec![],
        deny: vec![],
        resize: None,
        crash: None,
    }
}
impl WindowHost for Host {
    fn inventory(&mut self) -> io::Result<Inventory> {
        Ok(self.inventory.clone())
    }
    fn move_window(&mut self, expected: &Window, target: Bounds) -> io::Result<Bounds> {
        let data = fs::read_to_string(&self.path).expect("must have journal before first move");
        assert!(data.contains(&expected.id));
        let w = self
            .inventory
            .windows
            .iter_mut()
            .find(|w| w.id == expected.id)
            .unwrap();
        assert_eq!(expected, w);
        self.moves.push(w.process.clone());
        let index = self.moves.len();
        if self.deny.contains(&index) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        w.bounds = target;
        if self.resize == Some(index) {
            w.bounds.2 += 20;
        }
        if self.crash == Some(index) {
            panic!("interrupted before readback");
        }
        Ok(w.bounds)
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.path.parent().unwrap());
    }
}

#[test]
fn exact_preview_recheck_then_reverse_restore_and_refuse_double_apply() {
    let mut h = host("exact");
    let path = h.path.clone();
    let initial = h.inventory.clone();
    let w = test_workspace();
    let plan = w.preview(&h.inventory).unwrap();
    let report = w.apply(&path, &mut h, Some(&plan)).unwrap();
    assert!(report.success);
    assert_eq!(report.pending, 2);
    assert!(report
        .items
        .iter()
        .all(|i| i.outcome == Outcome::Moved && i.observed == i.target));
    assert!(w.apply(&path, &mut h, None).is_err());
    let result = restore(&path, &mut h).unwrap();
    assert!(result.success && result.pending == 0);
    assert_eq!(h.inventory, initial);
    assert_eq!(h.moves, ["one.exe", "two.exe", "two.exe", "one.exe"]);
    assert!(!path.exists());
    assert!(restore(&path, &mut h).is_err());
}

#[test]
fn denial_or_window_constrained_size_rolls_back_previous_edits() {
    for n in 1..=2 {
        let mut h = host(&format!("deny{n}"));
        let path = h.path.clone();
        let initial = h.inventory.clone();
        if n == 1 {
            h.deny.push(2);
        } else {
            h.resize = Some(2);
        }
        let report = test_workspace().apply(&path, &mut h, None).unwrap();
        assert!(!report.success);
        assert_eq!(report.pending, 0);
        assert_eq!(report.items[1].outcome, Outcome::Failed);
        assert!(!report.rollback.is_empty());
        assert_eq!(h.inventory, initial);
        assert!(!path.exists());
    }
}

#[test]
fn failed_rollback_stays_retryable_and_stale_preview_fails_without_writes() {
    let mut h = host("pending");
    let path = h.path.clone();
    let w = test_workspace();
    let plan = w.preview(&h.inventory).unwrap();
    h.inventory.windows[0].bounds.1 += 4;
    assert!(w.apply(&path, &mut h, Some(&plan)).is_err());
    assert!(!path.exists() && h.moves.is_empty());
    h.deny = vec![2, 3];
    let before = h.inventory.clone();
    let report = w.apply(&path, &mut h, None).unwrap();
    assert_eq!(report.pending, 1);
    assert!(path.exists());
    h.deny.clear();
    assert_eq!(restore(&path, &mut h).unwrap().pending, 0);
    assert_eq!(h.inventory, before);
    assert!(!path.exists());
}

#[test]
fn later_manual_changes_are_preserved_and_closed_windows_are_not_replaced() {
    let mut h = host("manual");
    let path = h.path.clone();
    test_workspace().apply(&path, &mut h, None).unwrap();
    h.inventory.windows[1].bounds.0 -= 10;
    h.inventory.windows[0].id = "window-3333333333333333".into();
    let before = h.inventory.clone();
    let result = restore(&path, &mut h).unwrap();
    assert_eq!(result.items[0].outcome, Outcome::Changed);
    assert_eq!(result.items[1].outcome, Outcome::Closed);
    assert_eq!(h.inventory, before);
    assert_eq!(h.moves.len(), 2);
    assert!(!path.exists());
}

#[test]
fn interruption_and_unplug_restore_the_window_inside_the_remaining_monitor() {
    let mut h = host("crash");
    let path = h.path.clone();
    h.crash = Some(1);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        test_workspace().apply(&path, &mut h, None).unwrap()
    }))
    .is_err());
    assert!(path.exists());
    h.inventory.displays.pop();
    let result = restore(&path, &mut h).unwrap();
    assert_eq!(result.items.len(), 1);
    assert!(result.items[0].fallback);
    assert!(h.inventory.displays[0]
        .work
        .contains(h.inventory.windows[0].bounds));
    assert_eq!(result.pending, 0);
}

#[test]
fn never_overwrite_a_foreign_journal_or_touch_a_window_while_protected() {
    let mut h = host("guard");
    let path = h.path.clone();
    fs::write(&path, b"newer").unwrap();
    assert!(test_workspace().apply(&path, &mut h, None).is_err());
    assert!(restore(&path, &mut h).is_err());
    assert!(keep(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"newer");
    assert!(h.moves.is_empty());
    fs::remove_file(&path).unwrap();
    test_workspace().apply(&path, &mut h, None).unwrap();
    h.inventory.windows[0].state = WindowState::Maximized;
    let result = restore(&path, &mut h).unwrap();
    assert!(!result.success);
    assert_eq!(result.pending, 1);
    assert!(path.exists());
    let initial = h.inventory.clone();
    keep(&path).unwrap();
    assert_eq!(initial, h.inventory);
    assert!(!path.exists());
}
