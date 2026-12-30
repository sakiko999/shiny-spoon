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

/// Normalize only phonetic queries. Preserve punctuation and whitespace for
/// literal matches (including program names such as C++ and .NET).
fn phonetic_key(query: &str) -> Option<String> {
    let mut key = String::new();
    for ch in query.chars() {
        match ch {
            'a'..='z' | '0'..='9' => key.push(ch),
            'ü' => key.push('v'),
            '-' | '\'' | '’' => {}
            ch if ch.is_whitespace() => {}
            _ => return None,
        }
    }
    (key.len() >= 2 && key.bytes().any(|c| c.is_ascii_alphabetic())).then_some(key)
}

fn phonetic_score(key: &str, name: &str) -> Option<i32> {
    use pinyin::ToPinyin;
    if name.is_ascii() {
        return None;
    }
    let mut full = String::new();
    let mut initials = String::new();
    let mut has_han = false;
    let mut prev = None;
    let mut chars = name.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_alphanumeric() {
            full.push(ch);
            initials.push(ch);
        } else if let Some(py) = ch.to_pinyin() {
            has_han = true;
            // Prefer common app-name readings without expanding every
            // combination of polyphonic characters.
            let syllable = match (prev, ch, chars.peek().copied()) {
                (Some('音' | '声' | '器'), '乐', _) => "yue",
                (Some('银'), '行', _) => "hang",
                (_, '重', Some('庆' | '复' | '启' | '装')) => "chong",
                _ => py.plain(),
            };
            full.push_str(syllable);
            if let Some(first) = syllable.chars().next() {
                initials.push(first);
            }
        }
        prev = Some(ch);
    }
    if !has_han {
        return None;
    }
    // All phonetic scores, even with a pin preference, are lower than
    // literal exact and prefix hits. Keep subsequences below this band.
    if full == key {
        Some(690)
    } else if initials == key {
        Some(670)
    } else if full.starts_with(key) {
        Some(520)
    } else if initials.starts_with(key) {
        Some(500)
    } else if full.contains(key) {
        Some(380)
    } else if initials.contains(key) {
        Some(350)
    } else {
        None
    }
}

fn name_score(q: &str, phonetic: Option<&str>, name: &str) -> Option<i32> {
    let direct = score_lowercase(q, name);
    if direct.is_some_and(|score| score >= 690) {
        return direct;
    }
    direct.max(phonetic.and_then(|key| phonetic_score(key, name)))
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

    let phonetic = phonetic_key(&q);
    let mut candidates = Vec::new();
    let mut consider = |item, location, folder, fallback| {
        let item: &AppItem = item;
        let name = item.name.to_lowercase();
        if let Some(score) = name_score(&q, phonetic.as_deref(), &name).or(fallback) {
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
                    let fallback = name_score(&q, phonetic.as_deref(), &folder.name.to_lowercase())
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

#[cfg(test)]
mod pinyin_tests {
    use super::*;
    use crate::{AppTarget, FolderItem, FolderSize};

    fn item(id: &str, name: &str) -> AppItem {
        AppItem {
            id: id.into(),
            name: name.into(),
            target: AppTarget::ShellApp { aumid: id.into() },
            icon_path: None,
            accent_hex: None,
        }
    }

    #[test]
    fn pinyin_keeps_exact_names_and_source_identity_ahead_of_aliases() {
        let board = Board {
            dock: vec![item("message", "微信")],
            ..Board::default()
        };
        for q in ["WX", "weixin", "wei xin", "Wei-Xin"] {
            let catalog = [item("exact", q), item("message", "微信 桌面版")];
            let hits = search_apps(&board, &catalog, q, 10);
            assert_eq!(hits.len(), 2, "{q}");
            assert_eq!(hits[0].item.id, "exact");
            assert_eq!(hits[1].location, Some(ItemLocation::Dock { index: 0 }));
        }
        assert_eq!(
            search_apps(&board, &[item("message", "WX")], "wx", 1)[0].location,
            None
        );
        assert!(search_apps(&board, &[], "- -", 9).is_empty());
    }

    #[test]
    fn mixed_names_common_readings_and_folder_fallback_work_offline() {
        for (name, query) in [
            ("QQ音乐", "qqyy"),
            ("网易云音乐", "wangyiyunyinyue"),
            ("中国银行", "zhongguoyinhang"),
            ("重庆出行", "chongqing"),
            ("计算器", "JSQ"),
            ("天气 2026", "tianqi2026"),
            ("📁 文件管理", "wenjian"),
        ] {
            assert_eq!(
                search_apps(&Board::default(), &[item("app", name)], query, 5).len(),
                1,
                "{name} {query}"
            );
        }
        let mut b = Board::default();
        b.pages[0].slots.push(Slot::Folder(FolderItem {
            id: "f".into(),
            name: "办公工具".into(),
            size: FolderSize::Medium,
            items: vec![item("file", "File")],
        }));
        let hits = search_apps(&b, &[item("literal", "bggj")], "bggj", 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].item.id, "literal");
        assert_eq!(hits[1].folder_name.as_deref(), Some("办公工具"));
    }
}
