use deck_core::cards::{CardFile, CardPack, Content};
use std::{fs, path::PathBuf};

const SAMPLE: &str = r#"{"version":1,"name":"Today","cards":[
{"id":"one","title":"Daily checklist","icon":{"file":"mark.icon.json"},
"content":{"kind":"checklist","items":["Install candidate","Check layout"]}},
{"id":"docs","title":"Find local docs","content":{"kind":"search","query":"docs"}},
{"id":"dev","title":"Tools","content":{"kind":"page","number":3}},
{"id":"progress","title":"Upgrade","content":{"kind":"progress","value":42,"label":"Verified"}},
{"id":"note","title":"Note","content":{"kind":"note","text":"A local note."}}
]}"#;
const MARK: &str = r##"{"rows":["....","...#","#.#.",".#.."]}"##;

struct Root(PathBuf);
impl Root {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("deck-cards-{}-{name}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("cards.json"), SAMPLE).unwrap();
        fs::write(root.join("mark.icon.json"), MARK).unwrap();
        Self(root)
    }
    fn source(&self) -> PathBuf {
        self.0.join("cards.json")
    }
    fn state(&self) -> PathBuf {
        self.0.join("cards-state.json")
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exported_pack_is_self_contained_and_excludes_private_checkmarks() {
    let dir = Root::new("portable");
    let mut state = CardFile::open(&dir.state()).unwrap();
    assert!(state.pack().is_none());
    state.install(&dir.source()).unwrap();
    assert_eq!(state.pack().unwrap().cards().len(), 5);
    assert_eq!(
        state.pack().unwrap().cards()[0].pixels().unwrap()[1],
        "...#"
    );
    assert!(!state.checked(0, 0));
    state.toggle(0, 0).unwrap();
    assert!(state.checked(0, 0));
    assert!(state.toggle(0, 5).is_err());
    assert!(state.toggle(1, 0).is_err());
    state.install(&dir.source()).unwrap();
    assert!(state.checked(0, 0));
    let mut state = CardFile::open(&dir.state()).unwrap();
    assert!(state.checked(0, 0));
    fs::remove_file(dir.0.join("mark.icon.json")).unwrap();
    let export = dir.0.join("portable.json");
    state.export(&export).unwrap();
    assert!(state.export(&export).is_err());
    let json = fs::read_to_string(&export).unwrap();
    assert!(!json.contains("mark.icon.json") && !json.contains("checked"));
    let pack = CardPack::open(&export).unwrap();
    assert_eq!(pack, state.pack().unwrap().clone());
    assert!(matches!(pack.cards()[1].content(), Content::Search{query} if query=="docs"));
    state.remove().unwrap();
    assert!(!dir.state().exists());
    state.install(&export).unwrap();
    assert!(!state.checked(0, 0));
}

#[test]
fn icon_names_cannot_traverse_redirect_or_select_devices() {
    let dir = Root::new("path");
    for name in [
        "../a.icon.json",
        "icons/mark.icon.json",
        r"dir\\mark.icon.json",
        "http://example.org/file.icon.json",
        "/data.icon.json",
        "mark.icon.json:stream",
        "CON.icon.json",
        "aux.icon.json",
        "Nul.icon.json",
        "COM1.icon.json",
        "a..icon.json",
        "other.exe",
    ] {
        fs::write(dir.source(), SAMPLE.replace("mark.icon.json", name)).unwrap();
        assert!(CardPack::open(&dir.source()).is_err(), "{name}");
    }
    #[cfg(unix)]
    {
        fs::write(dir.source(), SAMPLE).unwrap();
        let old = dir.0.join("mark.icon.json");
        fs::rename(&old, dir.0.join("real.json")).unwrap();
        std::os::unix::fs::symlink("real.json", &old).unwrap();
        assert!(CardPack::open(&dir.source()).is_err());
    }
}

#[test]
fn reject_bad_schema_and_resource_limits_without_damaging_the_active_pack() {
    let dir = Root::new("limits");
    let mut state = CardFile::open(&dir.state()).unwrap();
    state.install(&dir.source()).unwrap();
    let old = fs::read(dir.state()).unwrap();
    for (from, to) in [
        ("\"version\":1", "\"version\":2"),
        ("42", "101"),
        ("\"number\":3", "\"number\":0"),
        ("\"id\":\"dev\"", "\"id\":\"docs\""),
        ("checklist", "command"),
        ("\"docs\"", "\"\""),
        ("\"query\":", r#""executable":"C:/run.exe","query":"#),
        ("local note", r#"note\u0000"#),
        ("Install candidate", "Check layout"),
        ("Tools", r#"\u202e"#),
    ] {
        fs::write(dir.source(), SAMPLE.replace(from, to)).unwrap();
        assert!(state.install(&dir.source()).is_err(), "{from} {to}");
        assert_eq!(fs::read(dir.state()).unwrap(), old);
    }
    fs::write(dir.source(), format!("{SAMPLE}{}", " ".repeat(65536))).unwrap();
    assert!(state.install(&dir.source()).is_err());
    fs::write(dir.source(), SAMPLE).unwrap();
    for bad in [
        format!("{MARK}{}", " ".repeat(4096)),
        MARK.replace('#', "o"),
        MARK.replace("...#", "."),
        MARK.replace('#', "."),
    ] {
        fs::write(dir.0.join("mark.icon.json"), bad).unwrap();
        assert!(state.install(&dir.source()).is_err());
        assert_eq!(fs::read(dir.state()).unwrap(), old);
    }
}

#[test]
fn state_only_retains_checks_matching_unchanged_task_names_and_rejects_external_edits() {
    let dir = Root::new("edits");
    let mut state = CardFile::open(&dir.state()).unwrap();
    state.install(&dir.source()).unwrap();
    state.toggle(0, 0).unwrap();
    fs::write(
        dir.source(),
        SAMPLE.replace(
            "\"Install candidate\",\"Check layout\"",
            "\"Review\",\"Install candidate\"",
        ),
    )
    .unwrap();
    state.install(&dir.source()).unwrap();
    assert!(!state.checked(0, 0) && state.checked(0, 1));
    fs::write(dir.state(), b"external replacement").unwrap();
    assert!(state.toggle(0, 1).is_err());
    assert!(state.checked(0, 1));
    assert!(state.remove().is_err());
    assert!(CardFile::open(&dir.state()).is_err());
    assert_eq!(fs::read(dir.state()).unwrap(), b"external replacement");
}

#[test]
fn icon_budget_counts_each_read_and_state_cannot_indirectly_open_files() {
    let dir = Root::new("budget");
    let mut input: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
    fs::write(dir.0.join("mark.icon.json"), format!("{MARK:<4096}")).unwrap();
    for index in 1..5 {
        input["cards"][index]["icon"] = input["cards"][0]["icon"].clone();
        fs::write(dir.source(), input.to_string()).unwrap();
        assert_eq!(CardPack::open(&dir.source()).is_ok(), index < 4);
    }
    let mut disk = serde_json::json!({"pack": serde_json::from_str::<serde_json::Value>(SAMPLE).unwrap(), "checked":[[false,false],[],[],[],[]]});
    fs::write(dir.state(), disk.to_string()).unwrap();
    assert!(CardFile::open(&dir.state()).is_err());
    disk["pack"]["cards"][0]["icon"] = serde_json::from_str(MARK).unwrap();
    fs::write(dir.state(), disk.to_string()).unwrap();
    assert!(CardFile::open(&dir.state()).is_ok());
    disk["checked"][0] = serde_json::json!([true]);
    fs::write(dir.state(), disk.to_string()).unwrap();
    assert!(CardFile::open(&dir.state()).is_err());
}
