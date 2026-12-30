use deck_core::workspace::{
    Bounds, Display, Inventory, Operation, Outcome, Window, WindowState, Workspace,
};
fn fixture() -> Inventory {
    Inventory {
        version: 1,
        displays: vec![
            Display {
                id: "display-1111111111111111".into(),
                primary: true,
                work: Bounds(0, 40, 1920, 1080),
            },
            Display {
                id: "display-2222222222222222".into(),
                primary: false,
                work: Bounds(-1536, -300, 0, 600),
            },
        ],
        windows: vec![
            Window {
                id: "window-1111111111111111".into(),
                process: "Code.exe".into(),
                bounds: Bounds(80, 60, 1100, 820),
                state: WindowState::Normal,
            },
            Window {
                id: "window-2222222222222222".into(),
                process: "Terminal.exe".into(),
                bounds: Bounds(-1400, -200, -80, 400),
                state: WindowState::Normal,
            },
        ],
    }
}

const PLAN: &str = r#"{"version":1,"name":"Develop","placements":[
{"process":"code.EXE","display":"primary","frame":[0,0,6250,10000]},
{"process":"Terminal.exe","display":"secondary","frame":[0,0,10000,5000]},
{"process":"absent.exe","display":"primary","frame":[0,0,10000,10000]}
]}"#;

#[test]
fn exact_plan_handles_negative_origins_reserved_work_areas_and_missing_apps() {
    let workspace = Workspace::parse(PLAN.as_bytes()).unwrap();
    let inventory = fixture();
    let before = inventory.clone();
    let plan = workspace.preview(&inventory).unwrap();
    assert_eq!(plan.operation, Operation::Preview);
    assert_eq!(plan.items[0].target, Some(Bounds(0, 40, 1200, 1080)));
    assert_eq!(plan.items[1].target, Some(Bounds(-1536, -300, 0, 150)));
    assert_eq!(plan.items[1].outcome, Outcome::Planned);
    assert_eq!(plan.items[2].outcome, Outcome::Missing);
    assert_eq!(plan.items[2].target, None);
    assert_eq!(inventory, before);
    let replay = Inventory::parse(inventory.json().unwrap().as_bytes()).unwrap();
    assert_eq!(workspace.preview(&replay).unwrap(), plan);
    assert!(!plan.json().contains("title"));
    let mut unplugged = inventory;
    unplugged.displays.pop();
    let fallback = workspace.preview(&unplugged).unwrap();
    assert!(fallback.items[1].fallback);
    assert_eq!(fallback.items[1].target, Some(Bounds(0, 40, 1920, 560)));
}

#[test]
fn never_guess_the_target_or_move_protected_windows() {
    let w = Workspace::parse(PLAN.as_bytes()).unwrap();
    let mut inv = fixture();
    inv.windows[1].state = WindowState::Maximized;
    inv.windows.push(Window {
        id: "window-3333333333333333".into(),
        ..inv.windows[0].clone()
    });
    let report = w.preview(&inv).unwrap();
    assert_eq!(report.items[0].outcome, Outcome::Ambiguous);
    assert_eq!(report.items[1].outcome, Outcome::Protected);
    assert!(report.items.iter().all(|s| s.target.is_none()));
    let w = Workspace::parse(
        PLAN.replace(
            r#""code.EXE""#,
            r#""code.EXE","window":"window-3333333333333333""#,
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        w.preview(&inv).unwrap().items[0].id.as_deref(),
        Some("window-3333333333333333")
    );
    inv.windows[2].process = "other.exe".into();
    assert_eq!(w.preview(&inv).unwrap().items[0].outcome, Outcome::Missing);
}

#[test]
fn malformed_or_executable_payloads_fail_closed() {
    for (from, to) in [
        ("\"version\":1", "\"version\":0"),
        ("Develop", ""),
        ("code.EXE", "../x.exe"),
        ("code.EXE", "cmd.exe /c"),
        ("code.EXE", "program"),
        ("code.EXE", "foo:bar.exe"),
        ("Terminal.exe", "code.exe"),
        ("secondary", "display-1"),
        ("6250", "10001"),
        ("6250", "0"),
        ("6250", "500"),
        ("6250", "NaN"),
        ("\"name\":", r#""command":"run","name":"#),
    ] {
        assert!(
            Workspace::parse(PLAN.replace(from, to).as_bytes()).is_err(),
            "{from} {to}"
        );
    }
    let mut inventory = fixture();
    inventory.displays[0].work = Bounds(i32::MIN, 0, i32::MAX, 2);
    let w = Workspace::parse(PLAN.as_bytes()).unwrap();
    assert!(w.preview(&inventory).is_err());
    let mut inventory = fixture();
    inventory.windows[1].id = inventory.windows[0].id.clone();
    assert!(w.preview(&inventory).is_err());
    let mut inventory = fixture();
    inventory.displays[1].primary = true;
    assert!(w.preview(&inventory).is_err());
    assert!(Workspace::parse(format!("{PLAN}{}", " ".repeat(65536)).as_bytes()).is_err());
}

#[test]
fn capture_is_portable_and_clips_offscreen_windows_without_serializing_handles() {
    let mut inv = fixture();
    inv.windows[0].bounds = Bounds(-80, 0, 1300, 908);
    let w = Workspace::capture(&inv, "Editor").unwrap();
    let portable = w.json().unwrap();
    assert!(!portable.contains("window-"));
    assert!(portable.contains("display-2222222222222222"));
    let plan = Workspace::parse(portable.as_bytes())
        .unwrap()
        .preview(&inv)
        .unwrap();
    assert_eq!(plan.items[0].target, Some(Bounds(0, 40, 1300, 908)));
    assert_eq!(plan.items[1].target, Some(inv.windows[1].bounds));
    assert_eq!(plan.items[1].outcome, Outcome::Unchanged);
    inv.displays.pop();
    let plan = w.preview(&inv).unwrap();
    assert!(plan.items[1].fallback);
    assert!(inv.displays[0].work.contains(plan.items[1].target.unwrap()));
}
