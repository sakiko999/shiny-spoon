use crate::model::{AppItem, Board, ItemLocation, Slot};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct SearchResult {
    pub item: AppItem,
    pub location: Option<ItemLocation>,
    pub folder_name: Option<String>,
    pub score: i32,
}

/// Fuzzy score (higher is better; `None` means no match).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    score_lowercase(&query.trim().to_lowercase(), &candidate.to_lowercase())
}

fn score_lowercase(q: &str, c: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    if c == q {
        return Some(1000);
    }
    // Count characters, not encoded bytes. Leave enough space between bands
    // for the dock/page/folder preference to break close matches.
    if let Some(suffix) = c.strip_prefix(q) {
        return Some(850 - suffix.chars().take(100).count() as i32);
    }
    let word_hit = c
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| word.starts_with(q));
    if word_hit {
        return Some(720 - c.chars().take(150).count() as i32);
    }
    if let Some(pos) = c.find(q) {
        let start = c[..pos].chars().take(40).count() as i32;
        return Some(550 - start * 3 - c.chars().take(120).count() as i32);
    }

    // Subsequence fuzzy match
    let mut qi = q.chars().peekable();
    let mut score = 120i32;
    let mut last_match: Option<usize> = None;
    for (ci, ch) in c.chars().enumerate() {
        if qi.peek() == Some(&ch) {
            qi.next();
            if let Some(prev) = last_match {
                if ci == prev + 1 {
                    score = score.saturating_add(18);
                } else {
                    score -= ((ci - prev) as i32).min(12);
                }
            } else {
                score += (20 - ci as i32).max(0);
            }
            last_match = Some(ci);
        }
    }
    if qi.peek().is_none() {
        Some(score.clamp(10, 290))
    } else {
        None
    }
}

/// Search across dock, pages, folders, and optional discovered catalog. Deduplicated by target key.
pub fn search_apps(
    board: &Board,
    catalog: &[AppItem],
    query: &str,
    limit: usize,
) -> Vec<SearchResult> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }

    // Rank aliases before deduplicating. A dock nickname or folder-only match
    // must not hide an exact match in another source. Clone only final hits.
    struct Candidate<'a> {
        item: &'a AppItem,
        name: String,
        location: Option<ItemLocation>,
        folder: Option<&'a str>,
        score: i32,
    }

    let mut candidates = Vec::new();
    let mut consider = |item, location, folder, fallback| {
        let item: &AppItem = item;
        let name = item.name.to_lowercase();
        if let Some(score) = score_lowercase(&q, &name).or(fallback) {
            let preference = match location {
                Some(ItemLocation::Dock { .. }) => 15,
                Some(ItemLocation::PageSlot { .. }) => 10,
                Some(ItemLocation::FolderItem { .. }) => 5,
                None => 0,
            };
            candidates.push(Candidate {
                item,
                name,
                location,
                folder,
                score: score + preference,
            });
        }
    };

    for (index, item) in board.dock.iter().enumerate() {
        consider(item, Some(ItemLocation::Dock { index }), Some("Dock"), None);
    }
    for (page, contents) in board.pages.iter().enumerate() {
        for (slot, entry) in contents.slots.iter().enumerate() {
            match entry {
                Slot::App(item) => consider(
                    item,
                    Some(ItemLocation::PageSlot { page, slot }),
                    None,
                    None,
                ),
                Slot::Folder(folder) => {
                    let fallback = score_lowercase(&q, &folder.name.to_lowercase())
                        .map(|score| (score / 5).min(60));
                    for (item, app) in folder.items.iter().enumerate() {
                        consider(
                            app,
                            Some(ItemLocation::FolderItem {
                                page,
                                folder: slot,
                                item,
                            }),
                            Some(folder.name.as_str()),
                            fallback,
                        );
                    }
                }
            }
        }
    }
    for item in catalog {
        consider(item, None, Some("Installed"), None);
    }

    candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|hit| seen.insert(hit.item.dedup_key()))
        .take(limit)
        .map(|hit| SearchResult {
            item: hit.item.clone(),
            location: hit.location,
            folder_name: hit.folder.map(str::to_owned),
            score: hit.score,
        })
        .collect()
}
