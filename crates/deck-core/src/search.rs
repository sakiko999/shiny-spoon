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
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let c = candidate.to_lowercase();
    if c == q {
        return Some(1000);
    }
    if c.starts_with(&q) {
        return Some(850 - (c.len() as i32 - q.len() as i32).min(200));
    }
    // Word boundary match
    let word_hit = c
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|w| !w.is_empty() && w.starts_with(&q));
    if word_hit {
        return Some(720 - c.len().min(200) as i32);
    }
    if let Some(pos) = c.find(&q) {
        return Some(550 - (pos * 3) as i32 - (c.len().min(120) as i32));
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
                    score += 18;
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
        Some(score.max(10))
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
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    let mut seen = HashSet::new();

    for (i, a) in board.dock.iter().enumerate() {
        if let Some(score) = fuzzy_score(q, &a.name) {
            if seen.insert(a.dedup_key()) {
                results.push(SearchResult {
                    item: a.clone(),
                    location: Some(ItemLocation::Dock { index: i }),
                    folder_name: Some("Dock".into()),
                    score: score + 15,
                });
            }
        }
    }

    for (pi, page) in board.pages.iter().enumerate() {
        for (si, slot) in page.slots.iter().enumerate() {
            match slot {
                Slot::App(a) => {
                    if let Some(score) = fuzzy_score(q, &a.name) {
                        if seen.insert(a.dedup_key()) {
                            results.push(SearchResult {
                                item: a.clone(),
                                location: Some(ItemLocation::PageSlot { page: pi, slot: si }),
                                folder_name: None,
                                score: score + 10,
                            });
                        }
                    }
                }
                Slot::Folder(f) => {
                    let folder_boost = fuzzy_score(q, &f.name).map_or(0, |s| (s / 5).min(60));
                    for (ii, a) in f.items.iter().enumerate() {
                        let base = fuzzy_score(q, &a.name)
                            .or_else(|| (folder_boost > 0).then_some(folder_boost));
                        if let Some(score) = base {
                            if seen.insert(a.dedup_key()) {
                                results.push(SearchResult {
                                    item: a.clone(),
                                    location: Some(ItemLocation::FolderItem {
                                        page: pi,
                                        folder: si,
                                        item: ii,
                                    }),
                                    folder_name: Some(f.name.clone()),
                                    score: score + 5,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    for a in catalog {
        if let Some(score) = fuzzy_score(q, &a.name) {
            if seen.insert(a.dedup_key()) {
                results.push(SearchResult {
                    item: a.clone(),
                    location: None,
                    folder_name: Some("Installed".into()),
                    score,
                });
            }
        }
    }

    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.item.name.to_lowercase().cmp(&b.item.name.to_lowercase()))
    });
    results.truncate(limit);
    results
}
