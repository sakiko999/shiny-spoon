//! Portable cards are data, never scripts. Imported icons are resolved once
//! into a bounded pixel grid. Opening a saved pack never reads external assets.
use crate::document::{export_new, invalid, read};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

const FILE_LIMIT: usize = 64 * 1024;
const STATE_LIMIT: usize = 2 * FILE_LIMIT;
const ICON_LIMIT: usize = 4096;
const TOTAL_ICON_LIMIT: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Content {
    Note { text: String },
    Checklist { items: Vec<String> },
    Progress { value: u8, label: String },
    Page { number: u16 },
    Search { query: String },
}

fn label(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= max
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200e}'|'\u{200f}')
        })
}

fn identifier(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn icon_filename(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".icon.json") else {
        return false;
    };
    if !identifier(stem) {
        return false;
    }
    let stem = stem.to_ascii_lowercase();
    !matches!(stem.as_str(), "nul" | "aux" | "con" | "prn")
        && !["com", "lpt"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())
        })
}

impl Content {
    fn valid(&self) -> bool {
        match self {
            Self::Note { text } => label(text, 180),
            Self::Checklist { items } => {
                let mut names = HashSet::new();
                (1..=8).contains(&items.len())
                    && items.iter().all(|s| label(s, 48) && names.insert(s.trim()))
            }
            Self::Progress { value, label: text } => *value <= 100 && label(text, 48),
            Self::Page { number } => (1..=2048).contains(number),
            Self::Search { query } => label(query, 64),
        }
    }

    pub fn tasks(&self) -> &[String] {
        if let Self::Checklist { items } = self {
            items
        } else {
            &[]
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Pixels {
    rows: Vec<String>,
}

impl Pixels {
    fn validate(&self) -> io::Result<()> {
        let n = self.rows.len();
        if !(4..=32).contains(&n)
            || self
                .rows
                .iter()
                .any(|line| line.len() != n || !line.bytes().all(|c| matches!(c, b'.' | b'#')))
            || !self.rows.iter().any(|row| row.contains('#'))
        {
            return Err(invalid(
                "Expected a 4 to 32 pixel square icon using . and #",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
enum Icon {
    File { file: String },
    Inline(Pixels),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Card {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<Icon>,
    content: Content,
}

impl Card {
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn content(&self) -> &Content {
        &self.content
    }
    pub fn pixels(&self) -> Option<&[String]> {
        if let Some(Icon::Inline(pixels)) = &self.icon {
            Some(&pixels.rows)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardPack {
    version: u32,
    name: String,
    cards: Vec<Card>,
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    Ok(serde_json::from_slice(
        bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes),
    )?)
}

impl CardPack {
    fn validate(&self, allow_files: bool) -> io::Result<()> {
        if self.version != 1 || !label(&self.name, 40) || !(1..=12).contains(&self.cards.len()) {
            return Err(invalid(
                "Expected cards version 1 with a name and 1–12 cards",
            ));
        }
        let mut ids = HashSet::new();
        for c in &self.cards {
            if !identifier(&c.id)
                || !ids.insert(c.id.to_ascii_lowercase())
                || !label(&c.title, 40)
                || !c.content.valid()
            {
                return Err(invalid("Invalid card, duplicate ID or unsupported content"));
            }
            match &c.icon {
                Some(Icon::File { file }) if !allow_files || !icon_filename(file) => {
                    return Err(invalid("Use an adjacent NAME.icon.json file"))
                }
                Some(Icon::Inline(pixels)) => pixels.validate()?,
                _ => {}
            }
        }
        Ok(())
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let source = read(path, FILE_LIMIT)?.ok_or(io::ErrorKind::NotFound)?;
        let mut pack: Self = decode(&source)?;
        // Validate the entire manifest before opening any referenced resource.
        pack.validate(true)?;
        let mut remaining = TOTAL_ICON_LIMIT;
        for c in &mut pack.cards {
            if let Some(Icon::File { file }) = &c.icon {
                let bytes = read(&path.with_file_name(file), ICON_LIMIT.min(remaining))?
                    .ok_or(io::ErrorKind::NotFound)?;
                remaining -= bytes.len();
                let pixels: Pixels = decode(&bytes)?;
                pixels.validate()?;
                c.icon = Some(Icon::Inline(pixels));
            }
        }
        pack.validate(false)?;
        pack.encoded()?;
        Ok(pack)
    }

    fn encoded(&self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() > FILE_LIMIT {
            return Err(invalid("Expanded cards exceed 64 KiB"));
        }
        Ok(bytes)
    }
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct State {
    pack: CardPack,
    checked: Vec<Vec<bool>>,
}

impl State {
    fn validate(&self) -> io::Result<()> {
        self.pack.validate(false)?;
        self.pack.encoded()?;
        if self.checked.len() != self.pack.cards.len()
            || self
                .checked
                .iter()
                .zip(&self.pack.cards)
                .any(|(v, c)| v.len() != c.content.tasks().len())
        {
            return Err(invalid("Checklist state does not match cards"));
        }
        Ok(())
    }

    fn from_pack(pack: CardPack, prior: Option<&Self>) -> Self {
        let checked = pack
            .cards
            .iter()
            .map(|card| {
                let old = prior.and_then(|s| {
                    s.pack
                        .cards
                        .iter()
                        .enumerate()
                        .find(|(_, c)| c.id == card.id)
                        .map(|(i, c)| (&s.checked[i], c.content.tasks()))
                });
                card.content
                    .tasks()
                    .iter()
                    .map(|item| {
                        old.is_some_and(|(checks, tasks)| {
                            tasks
                                .iter()
                                .zip(checks)
                                .any(|(label, checked)| *checked && label == item)
                        })
                    })
                    .collect()
            })
            .collect();
        Self { pack, checked }
    }
}

pub struct CardFile {
    path: PathBuf,
    state: Option<State>,
    original: Option<Vec<u8>>,
}

impl CardFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        let original = read(path, STATE_LIMIT)?;
        let state: Option<State> = original.as_deref().map(decode).transpose()?;
        if let Some(s) = &state {
            s.validate()?;
        }
        Ok(Self {
            path: path.into(),
            state,
            original,
        })
    }
    pub fn pack(&self) -> Option<&CardPack> {
        self.state.as_ref().map(|s| &s.pack)
    }
    pub fn checked(&self, card: usize, item: usize) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.checked.get(card)?.get(item))
            .copied()
            .unwrap_or(false)
    }
    fn replace(&mut self, state: Option<State>) -> io::Result<()> {
        if self.original != read(&self.path, STATE_LIMIT)? {
            return Err(invalid("Cards changed externally. Reload before editing."));
        }
        if self.state == state {
            return Ok(());
        }
        if let Some(s) = &state {
            s.validate()?;
            let data = serde_json::to_vec(s)?;
            if data.len() > STATE_LIMIT {
                return Err(invalid("Cards state exceeds size limit"));
            }
            crate::store::write_atomic(&self.path, &data)?;
            self.original = Some(data);
        } else {
            fs::remove_file(&self.path)?;
            self.original = None;
        }
        self.state = state;
        Ok(())
    }

    pub fn install(&mut self, path: &Path) -> io::Result<()> {
        self.install_pack(CardPack::open(path)?)
    }
    pub fn install_pack(&mut self, pack: CardPack) -> io::Result<()> {
        pack.validate(false)?;
        self.replace(Some(State::from_pack(pack, self.state.as_ref())))
    }
    pub fn toggle(&mut self, card: usize, task: usize) -> io::Result<()> {
        let mut next = self.state.clone();
        let check = next
            .as_mut()
            .and_then(|s| s.checked.get_mut(card)?.get_mut(task))
            .ok_or_else(|| invalid("No such checklist entry"))?;
        *check = !*check;
        self.replace(next)
    }
    pub fn remove(&mut self) -> io::Result<()> {
        self.replace(None)
    }
    pub fn export(&self, path: &Path) -> io::Result<()> {
        let pack = self.pack().ok_or_else(|| invalid("No cards installed"))?;
        export_new(path, &pack.encoded()?)
    }
}
