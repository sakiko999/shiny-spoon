//! Write-ahead records scoped to an explicit workspace operation. The Windows
//! caller owns a session-wide lease. Every move also rechecks the live window.
use super::*;
use std::fs;

const JOURNAL_LIMIT: usize = 128 * 1024;

pub trait WindowHost {
    fn inventory(&mut self) -> io::Result<Inventory>;
    /// Verify identity and initial bounds, move without activation, and
    /// return the *measured* bounds, including any app-imposed constraints.
    fn move_window(&mut self, expected: &Window, target: Bounds) -> io::Result<Bounds>;
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    id: String,
    process: String,
    display: String,
    work: Bounds,
    original: Bounds,
    applied: Bounds,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    name: String,
    entries: Vec<Undo>,
}

impl Journal {
    fn validate(&self) -> io::Result<()> {
        let mut ids = HashSet::new();
        if self.version != 1
            || !validate_name(&self.name)
            || !(1..=MAX_RULES).contains(&self.entries.len())
            || self.entries.iter().any(|e| {
                !token(&e.id, "window-")
                    || !ids.insert(&e.id)
                    || !valid_process(&e.process)
                    || !e.original.valid()
                    || !e.applied.valid()
                    || !e.work.valid()
                    || !(token(&e.display, "display-") || token(&e.display, "transient-"))
            })
        {
            return Err(invalid("Invalid workspace recovery record"));
        }
        Ok(())
    }
}

struct Record<'a> {
    path: &'a Path,
    previous: Option<Vec<u8>>,
    journal: Journal,
}

impl<'a> Record<'a> {
    fn open(path: &'a Path) -> io::Result<Self> {
        let bytes = load(path, JOURNAL_LIMIT)?;
        let journal: Journal = decode(&bytes, JOURNAL_LIMIT)?;
        journal.validate()?;
        Ok(Self {
            path,
            previous: Some(bytes),
            journal,
        })
    }

    fn unchanged(&self) -> io::Result<()> {
        if read(self.path, JOURNAL_LIMIT)? != self.previous {
            return Err(invalid("Workspace recovery changed externally"));
        }
        Ok(())
    }

    fn save(&mut self) -> io::Result<()> {
        self.unchanged()?;
        if self.journal.entries.is_empty() {
            if self.previous.is_some() {
                fs::remove_file(self.path)?;
            }
            self.previous = None;
        } else {
            self.journal.validate()?;
            let data = serde_json::to_vec(&self.journal)?;
            if data.len() > JOURNAL_LIMIT {
                return Err(invalid("Workspace recovery exceeds limit"));
            }
            crate::store::write_atomic(self.path, &data)?;
            self.previous = Some(data);
        }
        Ok(())
    }
}

impl Workspace {
    /// A stale tray preview is never treated as user consent for a new plan.
    pub fn apply(
        &self,
        path: &Path,
        host: &mut impl WindowHost,
        confirmed: Option<&Report>,
    ) -> io::Result<Report> {
        if read(path, JOURNAL_LIMIT)?.is_some() {
            return Err(invalid(
                "Restore the pending workspace or keep its current positions first",
            ));
        }
        let inventory = host.inventory()?;
        let mut report = self.preview(&inventory)?;
        if confirmed.is_some_and(|p| p != &report) {
            return Err(invalid("Window layout changed since preview"));
        }
        report.operation = Operation::Apply;
        let mut record = Record {
            path,
            previous: None,
            journal: Journal {
                version: 1,
                name: self.name.clone(),
                entries: vec![],
            },
        };
        for item in &mut report.items {
            if item.outcome != Outcome::Planned {
                continue;
            }
            if !report.success {
                item.outcome = Outcome::Deferred;
                continue;
            }
            let Some(w) = inventory
                .windows
                .iter()
                .find(|w| Some(&w.id) == item.id.as_ref())
            else {
                return Err(invalid("Plan lost a window identity"));
            };
            let target = item.target.expect("planned target");
            // Re-enumerate before writing anything for this window. A user may
            // have adjusted it while an earlier window was responding.
            let ready = host.inventory().is_ok_and(|now| {
                now.validate().is_ok()
                    && now.displays == inventory.displays
                    && now.windows.contains(w)
            });
            if !ready {
                item.outcome = Outcome::Changed;
                report.success = false;
                continue;
            }
            let display = inventory
                .best_display(w.bounds)
                .unwrap_or_else(|| inventory.monitor("primary").0);
            record.journal.entries.push(Undo {
                id: w.id.clone(),
                process: w.process.clone(),
                display: display.id.clone(),
                work: display.work,
                original: w.bounds,
                applied: target,
            });
            if let Err(error) = record.save() {
                record.journal.entries.pop();
                if record.previous.is_none() {
                    return Err(error);
                }
                report.success = false;
                item.outcome = Outcome::Failed;
                continue;
            }
            item.observed = host.move_window(w, target).ok().filter(|r| r.valid());
            if item.observed == Some(target) {
                item.outcome = Outcome::Moved;
            } else {
                report.success = false;
                item.outcome = Outcome::Failed;
                if let Some(observed) = item.observed {
                    // Window constraints can force a different size. Keep the
                    // measured result so undo can distinguish a later user edit.
                    record.journal.entries.last_mut().unwrap().applied = observed;
                    record.save()?;
                }
            }
        }
        if report.success && !record.journal.entries.is_empty() {
            record.unchanged()?;
            let current = host.inventory();
            for item in report
                .items
                .iter_mut()
                .filter(|i| i.outcome == Outcome::Moved)
            {
                let live = current.as_ref().ok().and_then(|now| {
                    if now.displays != inventory.displays {
                        return None;
                    }
                    now.windows.iter().find(|w| {
                        Some(&w.id) == item.id.as_ref()
                            && w.process.eq_ignore_ascii_case(&item.process)
                            && w.state == WindowState::Normal
                    })
                });
                item.observed = live.map(|w| w.bounds);
                if item.observed != item.target {
                    item.outcome = Outcome::Changed;
                    report.success = false;
                }
            }
        }
        if !report.success && record.previous.is_some() {
            let rollback = record.revert(host)?;
            report.rollback = rollback.items;
        }
        report.pending = record.journal.entries.len();
        Ok(report)
    }
}

fn fit_to_screen(original: Bounds, work: Bounds) -> Bounds {
    let width = original.width().min(work.width());
    let height = original.height().min(work.height());
    let x = original.0.clamp(work.0, work.2 - width);
    let y = original.1.clamp(work.1, work.3 - height);
    Bounds(x, y, x + width, y + height)
}

fn visible(rect: Bounds, inventory: &Inventory) -> bool {
    inventory.displays.iter().any(|d| {
        d.work.intersection(rect).is_some_and(|r| {
            r.width() >= rect.width().min(80) && r.height() >= rect.height().min(40)
        })
    })
}

fn restore_one(entry: &mut Undo, host: &mut impl WindowHost) -> io::Result<Item> {
    let inventory = host.inventory()?;
    inventory.validate()?;
    let (d, fallback) = inventory.monitor(&entry.display);
    let mut item = Item {
        process: entry.process.clone(),
        id: Some(entry.id.clone()),
        display: d.id.clone(),
        fallback,
        before: None,
        target: None,
        observed: None,
        outcome: Outcome::Closed,
    };
    let Some(w) = inventory
        .windows
        .iter()
        .find(|w| w.id == entry.id && w.process == entry.process)
    else {
        return Ok(item);
    };
    item.before = Some(w.bounds);
    if w.state != WindowState::Normal {
        item.outcome = Outcome::Deferred;
        return Ok(item);
    }
    // Preserve a deliberate new visible placement. If a display disappeared
    // and the old coordinates are unreachable, rescue the window on-screen.
    let target = if !fallback && d.work == entry.work && visible(entry.original, &inventory) {
        entry.original
    } else {
        fit_to_screen(entry.original, d.work)
    };
    if w.bounds == target {
        item.observed = Some(target);
        item.outcome = Outcome::Unchanged;
    } else if w.bounds != entry.applied && visible(w.bounds, &inventory) {
        item.outcome = Outcome::Changed;
    } else {
        item.target = Some(target);
        item.observed = host.move_window(w, target).ok().filter(|r| r.valid());
        item.outcome = if item.observed == Some(target) {
            Outcome::Restored
        } else {
            if let Some(actual) = item.observed {
                entry.applied = actual;
            }
            Outcome::Failed
        };
    }
    Ok(item)
}

impl Record<'_> {
    fn revert(&mut self, host: &mut impl WindowHost) -> io::Result<Report> {
        let mut items = Vec::new();
        for index in (0..self.journal.entries.len()).rev() {
            self.unchanged()?;
            let item = restore_one(&mut self.journal.entries[index], host)?;
            if !matches!(item.outcome, Outcome::Failed | Outcome::Deferred) {
                self.journal.entries.remove(index);
            }
            self.save()?;
            items.push(item);
        }
        let pending = self.journal.entries.len();
        Ok(Report {
            version: 1,
            operation: Operation::Restore,
            name: self.journal.name.clone(),
            items,
            rollback: vec![],
            success: pending == 0,
            pending,
        })
    }
}

pub fn restore(path: &Path, host: &mut impl WindowHost) -> io::Result<Report> {
    Record::open(path)?.revert(host)
}

pub fn keep(path: &Path) -> io::Result<Report> {
    let mut record = Record::open(path)?;
    record.journal.entries.clear();
    record.save()?;
    Ok(Report {
        version: 1,
        operation: Operation::Keep,
        name: record.journal.name,
        items: vec![],
        rollback: vec![],
        pending: 0,
        success: true,
    })
}
