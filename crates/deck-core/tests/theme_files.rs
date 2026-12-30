use deck_core::theme::{Theme, ThemeFile, ThemeMotion};
use std::{fs, path::PathBuf};

const SAMPLE: &str = r##"{"version":1,"accent":"#218A77","text_percent":125,"spacing_percent":110,"motion":"reduced"}"##;

struct TestRoot(PathBuf);
impl TestRoot {
    fn new(id: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("deck-theme-{}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn schema_limits_palette_and_motion_never_override_accessibility() {
    let theme = Theme::parse(SAMPLE.as_bytes()).unwrap();
    assert_eq!(theme.accent(), Some(0x218a77));
    assert_eq!(theme.spacing_percent(), 110);
    assert_eq!(theme.text_scale(1.), 1.25);
    assert_eq!(theme.text_scale(2.25), 2.25);
    assert!(theme.reduced_motion(false));
    assert_eq!(theme.motion(), ThemeMotion::Reduced);
    assert!(Theme::default().reduced_motion(true));
    assert!(!Theme::default().reduced_motion(false));
    for (from, to) in [
        ("125", "99"),
        ("125", "226"),
        ("110", "79"),
        ("110", "126"),
        ("#218A77", "218A77"),
        ("#218A77", "#abcdé"),
        ("#218A77", "#12345678"),
        ("\"version\":1", "\"version\":2"),
        ("reduced", "script"),
        ("accent", "file"),
        ("\"motion\":", "\"motion\":\"system\",\"motion\":"),
    ] {
        assert!(
            Theme::parse(SAMPLE.replace(from, to).as_bytes()).is_err(),
            "{from} {to}"
        );
    }
    assert!(Theme::parse(format!("{SAMPLE}{}", " ".repeat(16385)).as_bytes()).is_err());
    assert!(Theme::parse(b"{}").is_err());
}

#[test]
fn round_trip_revert_no_op_and_reject_overwrites() {
    let base = TestRoot::new("roundtrip");
    let state = base.0.join("theme-state.json");
    let source = base.0.join("input.theme.json");
    let export = base.0.join("export.theme.json");
    fs::write(&source, SAMPLE).unwrap();
    let mut file = ThemeFile::open(&state).unwrap();
    assert!(file.restore().is_err());
    assert!(!state.exists());
    file.import(&source).unwrap();
    file.import(&source).unwrap();
    let live = file.active().clone();
    file.export(&export).unwrap();
    assert_eq!(Theme::parse(&fs::read(&export).unwrap()).unwrap(), live);
    assert!(file.export(&export).is_err());
    assert!(file.export(&state).is_err());
    assert!(!fs::read_to_string(&export).unwrap().contains("previous"));
    let mut reloaded = ThemeFile::open(&state).unwrap();
    reloaded.restore().unwrap();
    assert_eq!(reloaded.active(), &Theme::default());
    reloaded.restore().unwrap();
    assert_eq!(reloaded.active(), &live);
    reloaded.reset().unwrap();
    assert_eq!(ThemeFile::open(&state).unwrap().active(), &Theme::default());
    assert!(!base.0.join("board.json").exists());
}

#[test]
fn invalid_or_intervening_files_leave_active_and_previous_untouched() {
    let root = TestRoot::new("failure");
    let path = root.0.join("state.json");
    let source = root.0.join("new.theme.json");
    let mut themes = ThemeFile::open(&path).unwrap();
    fs::write(&source, SAMPLE).unwrap();
    themes.import(&source).unwrap();
    let original = fs::read(&path).unwrap();
    for invalid in [vec![b' '; 16385], b"invalid".to_vec(), b"{}".to_vec()] {
        fs::write(&source, invalid).unwrap();
        assert!(themes.import(&source).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    let current = themes.active().clone();
    fs::write(&path, b"newer data").unwrap();
    assert!(themes.restore().is_err());
    assert!(themes.reset().is_err());
    assert_eq!(current, *themes.active());
    assert_eq!(fs::read(&path).unwrap(), b"newer data");
    assert!(ThemeFile::open(&path).is_err());
}

#[cfg(unix)]
#[test]
fn never_follow_shortcut_to_an_external_file() {
    let dir = TestRoot::new("symlink");
    let path = dir.0.join("state.json");
    let other = dir.0.join("other.theme.json");
    fs::write(&other, SAMPLE).unwrap();
    let mut file = ThemeFile::open(&path).unwrap();
    let link = dir.0.join("linked");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert!(file.import(&link).is_err());
    assert!(file.export(&link).is_err());
    assert_eq!(fs::read_to_string(other).unwrap(), SAMPLE);
}
