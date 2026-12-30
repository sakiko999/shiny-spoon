//! Per-display arrangement hints. Views contain no launch targets. A switch
//! redistributes the current slots, never deserializes a second application list.
use crate::document::{invalid, read};
use crate::{make_id, Board, Page, Slot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

const LIMIT: usize = 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Arrangement {
    id: String,
    order: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct View {
    display: String,
    cols: usize,
    rows: usize,
    ui_scale: f32,
    icon_size: f32,
    current: usize,
    pages: Vec<Arrangement>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    active: Option<String>,
    views: Vec<View>,
}

fn key(slot: &Slot) -> String {
    match slot {
        Slot::App(a) => make_id("app", &format!("{}:{}{}", a.id.len(), a.id, a.dedup_key())),
        Slot::Folder(f) => make_id("folder", &f.id),
    }
}

fn valid_key(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

impl Document {
    fn validate(&self) -> io::Result<()> {
        let mut ids = HashSet::new();
        if self.version != 1 || self.views.len() > 32 {
            return Err(invalid("Unsupported display profile"));
        }
        for v in &self.views {
            if !valid_key(&v.display, "display-")
                || !ids.insert(&v.display)
                || !(4..=12).contains(&v.cols)
                || !(3..=8).contains(&v.rows)
                || !(0.75..=1.5).contains(&v.ui_scale)
                || !(44.0..=92.).contains(&v.icon_size)
                || v.pages.len() > 2048
                || v.current >= v.pages.len()
            {
                return Err(invalid("Invalid display view"));
            }
            let mut pages = HashSet::new();
            for p in &v.pages {
                if p.id.is_empty()
                    || p.id.len() > 256
                    || p.id.chars().any(char::is_control)
                    || !pages.insert(&p.id)
                    || p.order.len() > 96
                    || p.order
                        .iter()
                        .any(|k| !valid_key(k, "app-") && !valid_key(k, "folder-"))
                {
                    return Err(invalid("Invalid display page"));
                }
            }
        }
        if self.active.as_ref().is_some_and(|d| !ids.contains(d)) {
            return Err(invalid("Unknown active display"));
        }
        Ok(())
    }
}

pub struct DisplayViews {
    path: PathBuf,
    data: Document,
    original: Option<Vec<u8>>,
}

impl DisplayViews {
    pub fn open(path: &Path) -> io::Result<Self> {
        let original = read(path, LIMIT)?;
        let data = match &original {
            Some(bytes) => serde_json::from_slice(bytes)?,
            None => Document {
                version: 1,
                active: None,
                views: Vec::new(),
            },
        };
        data.validate()?;
        Ok(Self {
            path: path.into(),
            data,
            original,
        })
    }

    pub fn remember(&mut self, display: &str, board: &Board, current: usize) -> io::Result<()> {
        let settings = &board.settings;
        let view = View {
            display: display.to_owned(),
            cols: settings.cols,
            rows: settings.rows,
            ui_scale: settings.ui_scale,
            icon_size: settings.icon_size,
            current: current.min(board.pages.len().saturating_sub(1)),
            pages: board
                .pages
                .iter()
                .map(|p| Arrangement {
                    id: p.id.clone(),
                    order: p.slots.iter().map(key).collect(),
                })
                .collect(),
        };
        let mut next = self.data.clone();
        next.active = Some(display.to_owned());
        if let Some(existing) = next.views.iter_mut().find(|v| v.display == display) {
            *existing = view;
        } else {
            next.views.push(view);
        }
        next.validate()?;
        if next == self.data {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&next)?;
        if bytes.len() > LIMIT {
            return Err(invalid("Display profile too large"));
        }
        if read(&self.path, LIMIT)? != self.original {
            return Err(invalid("Display profile changed externally"));
        }
        crate::store::write_atomic(&self.path, &bytes)?;
        self.original = Some(bytes);
        self.data = next;
        Ok(())
    }

    /// A layout recovery or manual edit made while stopped takes precedence.
    pub fn resume(&self, display: &str, board: &mut Board) -> Option<usize> {
        if self.data.active.as_deref() == Some(display) {
            let v = self.data.views.iter().find(|v| v.display == display)?;
            Some(v.current.min(board.pages.len().saturating_sub(1)))
        } else {
            self.restore(display, board)
        }
    }

    pub fn restore(&self, display: &str, board: &mut Board) -> Option<usize> {
        let v = self.data.views.iter().find(|v| v.display == display)?;
        // An ambiguous page ID must not overwrite a different page's order.
        let mut ids = HashSet::new();
        if board.pages.iter().any(|p| !ids.insert(&p.id)) {
            return None;
        }
        let live_ids: HashSet<_> = board.pages.iter().map(|p| p.id.clone()).collect();
        let mut indices: HashMap<String, VecDeque<usize>> = HashMap::new();
        let mut live = Vec::new();
        let mut pages = Vec::new();
        for page in std::mem::take(&mut board.pages) {
            let start = live.len();
            for slot in page.slots {
                indices.entry(key(&slot)).or_default().push_back(live.len());
                live.push(Some(slot));
            }
            pages.push((page.id, start..live.len()));
        }
        let mut positions = HashMap::new();
        for pg in &v.pages {
            let mut page = Page::new(&pg.id);
            for token in &pg.order {
                if let Some(slot) = indices
                    .get_mut(token)
                    .and_then(VecDeque::pop_front)
                    .and_then(|i| live[i].take())
                {
                    page.slots.push(slot);
                }
            }
            if !page.slots.is_empty() || live_ids.contains(&pg.id) {
                positions.insert(pg.id.clone(), board.pages.len());
                board.pages.push(page);
            }
        }
        // Unmatched new/edited targets remain on their page where possible.
        for (id, range) in pages {
            let was_empty = range.is_empty();
            let remaining = range.filter_map(|i| live[i].take()).collect::<Vec<_>>();
            if let Some(&index) = positions.get(&id) {
                board.pages[index].slots.extend(remaining);
            } else if was_empty || !remaining.is_empty() {
                board.pages.push(Page {
                    id,
                    slots: remaining,
                });
            }
        }
        if board.pages.is_empty() {
            board.pages.push(Page::new("page-1"));
        }
        let current = positions
            .get(&v.pages[v.current].id)
            .copied()
            .unwrap_or(v.current);
        board.settings.ui_scale = v.ui_scale;
        board.settings.icon_size = v.icon_size;
        Some(crate::edit::change_grid(board, current, v.cols, v.rows))
    }
}
