//! Data-only workspaces. Plans use physical desktop pixels and display work
//! areas, never window titles, shell commands, executable paths or percentages
//! of the virtual desktop (which can include gaps between monitors).
use crate::document::{export_new, invalid, read};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io, path::Path};

const PLAN_LIMIT: usize = 64 * 1024;
const INVENTORY_LIMIT: usize = 1024 * 1024;
const MAX_RULES: usize = 32;
const UNITS: i32 = 10000;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bounds(pub i32, pub i32, pub i32, pub i32);

impl Bounds {
    pub fn valid(self) -> bool {
        let Self(l, t, r, b) = self;
        l < r
            && t < b
            && [l, t, r, b]
                .iter()
                .all(|v| (-1_000_000..=1_000_000).contains(v))
    }
    pub fn width(self) -> i32 {
        self.2.saturating_sub(self.0)
    }
    pub fn height(self) -> i32 {
        self.3.saturating_sub(self.1)
    }
    pub fn contains(self, other: Self) -> bool {
        self.0 <= other.0 && self.1 <= other.1 && self.2 >= other.2 && self.3 >= other.3
    }
    pub fn intersection(self, other: Self) -> Option<Self> {
        let r = Self(
            self.0.max(other.0),
            self.1.max(other.1),
            self.2.min(other.2),
            self.3.min(other.3),
        );
        r.valid().then_some(r)
    }

    fn area(self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }
    fn relative(self, work: Self) -> Self {
        let fraction = |p: i32, total: i32| {
            ((i64::from(p) * i64::from(UNITS) + i64::from(total / 2)) / i64::from(total)) as i32
        };
        Self(
            fraction(self.0 - work.0, work.width()),
            fraction(self.1 - work.1, work.height()),
            fraction(self.2 - work.0, work.width()),
            fraction(self.3 - work.1, work.height()),
        )
    }

    fn place(self, work: Self) -> Self {
        let pixel =
            |n: i32, extent: i32| ((i64::from(n) * i64::from(extent) + 5000) / 10000) as i32;
        Self(
            work.0 + pixel(self.0, work.width()),
            work.1 + pixel(self.1, work.height()),
            work.0 + pixel(self.2, work.width()),
            work.1 + pixel(self.3, work.height()),
        )
    }
    fn valid_frame(self) -> bool {
        Self(0, 0, UNITS, UNITS).contains(self) && self.width() >= 1000 && self.height() >= 1000
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Display {
    pub id: String,
    pub primary: bool,
    pub work: Bounds,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowState {
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
    Protected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub id: String,
    pub process: String,
    pub bounds: Bounds,
    pub state: WindowState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub version: u32,
    pub displays: Vec<Display>,
    pub windows: Vec<Window>,
}

fn token(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn valid_process(name: &str) -> bool {
    (5..=255).contains(&name.len())
        && name.trim() == name
        && name.to_ascii_lowercase().ends_with(".exe")
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

fn validate_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
}

fn load(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    read(path, limit)?.ok_or_else(|| io::ErrorKind::NotFound.into())
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8], limit: usize) -> io::Result<T> {
    if bytes.len() > limit {
        return Err(invalid("Workspace document exceeds size limit"));
    }
    Ok(serde_json::from_slice(
        bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes),
    )?)
}

impl Inventory {
    pub fn validate(&self) -> io::Result<()> {
        if self.version != 1
            || self.displays.is_empty()
            || self.displays.len() > 64
            || self.windows.len() > 1024
            || self.displays.iter().filter(|d| d.primary).count() != 1
        {
            return Err(invalid("Invalid display or window inventory"));
        }
        let mut ids = HashSet::new();
        for d in &self.displays {
            if !(token(&d.id, "display-") || token(&d.id, "transient-"))
                || !ids.insert(&d.id)
                || !d.work.valid()
                || d.work.width() < 160
                || d.work.height() < 96
            {
                return Err(invalid("Invalid display bounds or duplicate identity"));
            }
        }
        for w in &self.windows {
            if !token(&w.id, "window-")
                || !ids.insert(&w.id)
                || !valid_process(&w.process)
                || !w.bounds.valid()
            {
                return Err(invalid("Invalid window bounds, process or identity"));
            }
        }
        Ok(())
    }

    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let doc: Self = decode(bytes, INVENTORY_LIMIT)?;
        doc.validate()?;
        Ok(doc)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::parse(&load(path, INVENTORY_LIMIT)?)
    }
    pub fn json(&self) -> io::Result<String> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }
    fn monitor(&self, id: &str) -> (&Display, bool) {
        let primary = self
            .displays
            .iter()
            .find(|d| d.primary)
            .expect("validated primary display");
        match id {
            "primary" => (primary, false),
            "secondary" if self.displays.len() == 2 => {
                (self.displays.iter().find(|d| !d.primary).unwrap(), false)
            }
            _ => self
                .displays
                .iter()
                .find(|d| d.id == id)
                .map_or((primary, true), |d| (d, false)),
        }
    }

    fn best_display(&self, rect: Bounds) -> Option<&Display> {
        self.displays
            .iter()
            .filter_map(|d| d.work.intersection(rect).map(|r| (d, r.area())))
            .max_by_key(|(d, area)| (*area, d.primary))
            .map(|(d, _)| d)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Placement {
    process: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<String>,
    display: String,
    frame: Bounds,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    version: u32,
    name: String,
    placements: Vec<Placement>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Preview,
    Apply,
    Restore,
    Keep,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Planned,
    Missing,
    Ambiguous,
    Protected,
    TooSmall,
    Unchanged,
    Moved,
    Changed,
    Failed,
    Restored,
    Closed,
    Deferred,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Item {
    pub process: String,
    pub id: Option<String>,
    pub display: String,
    pub fallback: bool,
    pub before: Option<Bounds>,
    pub target: Option<Bounds>,
    pub observed: Option<Bounds>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Report {
    pub version: u32,
    pub name: String,
    pub operation: Operation,
    pub items: Vec<Item>,
    pub rollback: Vec<Item>,
    pub pending: usize,
    pub success: bool,
}

impl Report {
    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("finite workspace report")
    }
}

impl Workspace {
    fn validate(&self) -> io::Result<()> {
        if self.version != 1
            || !validate_name(&self.name)
            || !(1..=MAX_RULES).contains(&self.placements.len())
        {
            return Err(invalid(
                "Expected workspace v1, a name and 1 to 32 placements",
            ));
        }
        for (i, p) in self.placements.iter().enumerate() {
            if !valid_process(&p.process)
                || p.window.as_deref().is_some_and(|id| !token(id, "window-"))
                || (!matches!(p.display.as_str(), "primary" | "secondary")
                    && !token(&p.display, "display-"))
                || !p.frame.valid_frame()
            {
                return Err(invalid("Invalid workspace selector, display or frame"));
            }
            if self.placements[..i].iter().any(|other| {
                (p.window.is_some() && p.window == other.window)
                    || (p.process.eq_ignore_ascii_case(&other.process)
                        && (p.window.is_none() || other.window.is_none()))
            }) {
                return Err(invalid("Overlapping window selectors"));
            }
        }
        Ok(())
    }

    pub fn parse(bytes: &[u8]) -> io::Result<Self> {
        let doc: Self = decode(bytes, PLAN_LIMIT)?;
        doc.validate()?;
        Ok(doc)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::parse(&load(path, PLAN_LIMIT)?)
    }
    pub fn json(&self) -> io::Result<String> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }
    pub fn export(&self, path: &Path) -> io::Result<()> {
        export_new(path, self.json()?.as_bytes())
    }

    /// Capture only unambiguous, visible, non-special windows. Runtime keys
    /// never enter a portable export, even for multiple windows of one app.
    pub fn capture(inventory: &Inventory, name: &str) -> io::Result<Self> {
        inventory.validate()?;
        let mut placements = Vec::new();
        for w in &inventory.windows {
            if w.state != WindowState::Normal
                || inventory
                    .windows
                    .iter()
                    .any(|o| o.id != w.id && o.process.eq_ignore_ascii_case(&w.process))
            {
                continue;
            }
            let Some(d) = inventory.best_display(w.bounds) else {
                continue;
            };
            let display = if d.primary {
                "primary".to_string()
            } else if token(&d.id, "display-") {
                d.id.clone()
            } else if inventory.displays.len() == 2 {
                "secondary".to_string()
            } else {
                continue;
            };
            let Some(visible) = d.work.intersection(w.bounds) else {
                continue;
            };
            let frame = visible.relative(d.work);
            if frame.valid_frame() && visible.width() >= 160 && visible.height() >= 96 {
                placements.push(Placement {
                    process: w.process.clone(),
                    window: None,
                    display,
                    frame,
                });
            }
        }
        let doc = Self {
            version: 1,
            name: name.to_owned(),
            placements,
        };
        doc.validate()?;
        Ok(doc)
    }

    pub fn preview(&self, inventory: &Inventory) -> io::Result<Report> {
        inventory.validate()?;
        self.validate()?;
        let items = self
            .placements
            .iter()
            .map(|p| {
                let (d, fallback) = inventory.monitor(&p.display);
                let mut candidates = inventory.windows.iter().filter(|w| {
                    w.process.eq_ignore_ascii_case(&p.process)
                        && p.window.as_ref().is_none_or(|id| id == &w.id)
                });
                let mut item = Item {
                    process: p.process.clone(),
                    id: None,
                    display: d.id.clone(),
                    fallback,
                    before: None,
                    target: None,
                    observed: None,
                    outcome: Outcome::Missing,
                };
                if let Some(w) = candidates.next() {
                    if candidates.next().is_some() {
                        item.outcome = Outcome::Ambiguous;
                        return item;
                    }
                    item.id = Some(w.id.clone());
                    item.before = Some(w.bounds);
                    let target = p.frame.place(d.work);
                    if w.state != WindowState::Normal {
                        item.outcome = Outcome::Protected;
                    } else if target.width() < 160 || target.height() < 96 {
                        item.outcome = Outcome::TooSmall;
                    } else {
                        item.target = Some(target);
                        item.outcome = if target == w.bounds {
                            Outcome::Unchanged
                        } else {
                            Outcome::Planned
                        };
                    }
                }
                item
            })
            .collect();
        Ok(Report {
            version: 1,
            name: self.name.clone(),
            operation: Operation::Preview,
            items,
            rollback: vec![],
            pending: 0,
            success: true,
        })
    }
}

mod transaction;
pub use transaction::{keep, restore, WindowHost};
