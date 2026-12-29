use crate::layout::pack_page_slots;
use crate::model::{
    make_id, AppItem, Board, FolderItem, FolderSize, ItemLocation, Page, Slot, MAX_DOCK_ITEMS,
};
use std::collections::HashSet;

pub fn ensure_page(board: &mut Board, page_idx: usize) {
    while board.pages.len() <= page_idx {
        add_empty_page(board);
    }
}

fn unique_folder_id(board: &Board, seed: &str) -> String {
    let base = make_id("folder", seed);
    let mut id = base.clone();
    let mut suffix = 2;
    while find_slot_by_id(board, &id).is_some() {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

pub fn prune_empty_pages(board: &mut Board) {
    board.pages.retain(|p| !p.slots.is_empty());
    if board.pages.is_empty() {
        board.pages.push(Page::new("page-1"));
    }
}

pub fn get_app(board: &Board, loc: ItemLocation) -> Option<&AppItem> {
    match loc {
        ItemLocation::PageSlot { page, slot } => match board.pages.get(page)?.slots.get(slot)? {
            Slot::App(a) => Some(a),
            Slot::Folder(_) => None,
        },
        ItemLocation::FolderItem { page, folder, item } => {
            match board.pages.get(page)?.slots.get(folder)? {
                Slot::Folder(f) => f.items.get(item),
                Slot::App(_) => None,
            }
        }
        ItemLocation::Dock { index } => board.dock.get(index),
    }
}

pub fn get_folder(board: &Board, page: usize, slot: usize) -> Option<&FolderItem> {
    match board.pages.get(page)?.slots.get(slot)? {
        Slot::Folder(f) => Some(f),
        Slot::App(_) => None,
    }
}

fn push_slot_with_overflow(board: &mut Board, page_idx: usize, slot_idx: usize, slot: Slot) {
    let cap = board.settings.capacity();
    ensure_page(board, page_idx);
    let idx = slot_idx.min(board.pages[page_idx].slots.len());
    board.pages[page_idx].slots.insert(idx, slot);

    // Cascade overflow slots to subsequent pages using actual Bento cell occupancy.
    let mut cur = page_idx;
    while page_exceeds_rows(
        &board.pages[cur].slots,
        board.settings.cols,
        board.settings.rows,
        cap,
    ) && board.pages[cur].slots.len() > 1
    {
        let overflow = board.pages[cur].slots.pop().expect("len > 1");
        cur += 1;
        ensure_page(board, cur);
        board.pages[cur].slots.insert(0, overflow);
    }
}

fn page_exceeds_rows(slots: &[Slot], cols: usize, rows: usize, cap: usize) -> bool {
    let total_cells: usize = slots.iter().map(|s| s.span().0 * s.span().1).sum();
    if total_cells > cap {
        return true;
    }
    let placed = pack_page_slots(slots, cols, rows);
    placed.iter().any(|p| p.row + p.span_h > rows)
}

/// Take an `AppItem` out of `loc`.
/// Removing from a folder automatically dissolves the folder when 1 item remains (or deletes it at 0).
fn take_app_item(board: &mut Board, loc: ItemLocation) -> Option<AppItem> {
    match loc {
        ItemLocation::PageSlot { page, slot } => {
            let p = board.pages.get_mut(page)?;
            if slot >= p.slots.len() || p.slots[slot].is_folder() {
                return None;
            }
            match p.slots.remove(slot) {
                Slot::App(a) => Some(a),
                Slot::Folder(_) => None,
            }
        }
        ItemLocation::FolderItem { page, folder, item } => {
            let p = board.pages.get_mut(page)?;
            let Slot::Folder(f) = p.slots.get_mut(folder)? else {
                return None;
            };
            if item >= f.items.len() {
                return None;
            }
            let taken = f.items.remove(item);
            if f.items.len() == 1 {
                let remaining = f.items.remove(0);
                p.slots[folder] = Slot::App(remaining);
            } else if f.items.is_empty() {
                p.slots.remove(folder);
            }
            Some(taken)
        }
        ItemLocation::Dock { index } => {
            if index < board.dock.len() {
                Some(board.dock.remove(index))
            } else {
                None
            }
        }
    }
}

pub fn move_slot(
    board: &mut Board,
    from_page: usize,
    from_idx: usize,
    to_page: usize,
    to_idx: usize,
) -> bool {
    let Some(p) = board.pages.get_mut(from_page) else {
        return false;
    };
    if from_idx >= p.slots.len() {
        return false;
    }
    if from_page == to_page && from_idx == to_idx {
        return false;
    }
    let slot = p.slots.remove(from_idx);
    let adjusted = if from_page == to_page && from_idx < to_idx {
        to_idx.saturating_sub(1)
    } else {
        to_idx
    };
    push_slot_with_overflow(board, to_page, adjusted, slot);
    prune_empty_pages(board);
    true
}

/// Both drop operations validate the target kind first. Removing a source
/// can shift slots on the same page, but never changes a different target's
/// type. Imported IDs need not be unique, so do not search by the old ID.
fn take_for_drop(
    board: &mut Board,
    from: ItemLocation,
    page: usize,
    slot: usize,
) -> Option<(AppItem, usize)> {
    let source = match from {
        ItemLocation::PageSlot { page, slot } => Some((page, slot)),
        ItemLocation::FolderItem { page, folder, .. } => Some((page, folder)),
        ItemLocation::Dock { .. } => None,
    };
    if source == Some((page, slot)) {
        return None;
    }
    let old_len = board.pages[page].slots.len();
    let moving = take_app_item(board, from)?;
    let shift = source.is_some_and(|(p, s)| p == page && s < slot)
        && board.pages[page].slots.len() < old_len;
    Some((moving, slot - usize::from(shift)))
}

/// Merge an app into a new folder and return its position after reflow and pruning.
pub fn merge_into_folder(
    board: &mut Board,
    from: ItemLocation,
    target_page: usize,
    target_slot: usize,
    default_name: &str,
) -> Option<(usize, usize)> {
    let Slot::App(target) = board.pages.get(target_page)?.slots.get(target_slot)? else {
        return None;
    };
    let target = target.clone();
    let (moving, slot) = take_for_drop(board, from, target_page, target_slot)?;
    let folder_id = unique_folder_id(board, &format!("{}-{}", target.id, moving.id));
    board.pages[target_page].slots[slot] = Slot::Folder(FolderItem {
        id: folder_id.clone(),
        name: if default_name.is_empty() {
            "Folder".to_string()
        } else {
            default_name.to_string()
        },
        size: FolderSize::Medium,
        items: vec![target, moving],
    });
    // Reflow if upgrading 1×1 -> 2×2 pushes past row count.
    let cap = board.settings.capacity();
    let mut cur = target_page;
    while page_exceeds_rows(
        &board.pages[cur].slots,
        board.settings.cols,
        board.settings.rows,
        cap,
    ) && board.pages[cur].slots.len() > 1
    {
        let overflow = board.pages[cur].slots.pop().expect("len > 1");
        cur += 1;
        ensure_page(board, cur);
        board.pages[cur].slots.insert(0, overflow);
    }
    prune_empty_pages(board);
    find_slot_by_id(board, &folder_id)
}

/// Insert `from` app item (from a page, dock, OR another folder) into `(target_page, target_slot)`.
pub fn insert_into_folder(
    board: &mut Board,
    from: ItemLocation,
    target_page: usize,
    target_slot: usize,
) -> Option<(usize, usize)> {
    get_folder(board, target_page, target_slot)?;
    let (moving, slot) = take_for_drop(board, from, target_page, target_slot)?;
    let Slot::Folder(folder) = &mut board.pages[target_page].slots[slot] else {
        unreachable!("validated distinct folder target")
    };
    folder.items.push(moving);
    let page = board.pages[..target_page]
        .iter()
        .filter(|p| !p.slots.is_empty())
        .count();
    prune_empty_pages(board);
    Some((page, slot))
}

pub fn reorder_in_folder(
    board: &mut Board,
    page: usize,
    folder: usize,
    from: usize,
    to: usize,
) -> bool {
    let Some(Slot::Folder(f)) = board
        .pages
        .get_mut(page)
        .and_then(|p| p.slots.get_mut(folder))
    else {
        return false;
    };
    if from >= f.items.len() || to >= f.items.len() || from == to {
        return false;
    }
    let item = f.items.remove(from);
    f.items.insert(to, item);
    true
}

pub fn extract_from_folder(
    board: &mut Board,
    page: usize,
    folder: usize,
    item: usize,
    dest_page: usize,
    dest_slot: usize,
) -> bool {
    let taken = take_app_item(board, ItemLocation::FolderItem { page, folder, item });
    let Some(app) = taken else {
        return false;
    };
    push_slot_with_overflow(board, dest_page, dest_slot, Slot::App(app));
    prune_empty_pages(board);
    true
}

pub fn set_folder_size(board: &mut Board, page: usize, slot: usize, size: FolderSize) -> bool {
    let Some(Slot::Folder(f)) = board
        .pages
        .get_mut(page)
        .and_then(|p| p.slots.get_mut(slot))
    else {
        return false;
    };
    if f.size == size {
        return false;
    }
    f.size = size;
    // Allow overflow to next page cleanly if resized card exceeds page rows.
    let cap = board.settings.capacity();
    let mut cur = page;
    while page_exceeds_rows(
        &board.pages[cur].slots,
        board.settings.cols,
        board.settings.rows,
        cap,
    ) && board.pages[cur].slots.len() > 1
    {
        let overflow = board.pages[cur].slots.pop().expect("len > 1");
        cur += 1;
        ensure_page(board, cur);
        board.pages[cur].slots.insert(0, overflow);
    }
    true
}

pub fn cycle_folder_size(board: &mut Board, page: usize, slot: usize) -> bool {
    let Some(f) = get_folder(board, page, slot) else {
        return false;
    };
    let next = f.size.next();
    set_folder_size(board, page, slot, next)
}

pub fn create_empty_folder(
    board: &mut Board,
    page: usize,
    name: &str,
    size: FolderSize,
) -> (usize, usize) {
    ensure_page(board, page);
    let idx = board.pages[page].slots.len();
    let id = unique_folder_id(board, &format!("{name}-{page}-{idx}"));
    let folder = FolderItem {
        id: id.clone(),
        name: name.to_string(),
        size,
        items: Vec::new(),
    };
    push_slot_with_overflow(board, page, idx, Slot::Folder(folder));
    find_slot_by_id(board, &id).expect("new folder survives overflow")
}

pub fn move_to_dock(board: &mut Board, from: ItemLocation, dock_index: usize) -> bool {
    if let ItemLocation::Dock { index } = from {
        if index >= board.dock.len() {
            return false;
        }
        let dest = dock_index.min(board.dock.len() - 1);
        if index == dest {
            return false;
        }
        let item = board.dock.remove(index);
        board.dock.insert(dest, item);
        return true;
    }

    let Some(app) = take_app_item(board, from) else {
        return false;
    };
    let dest = dock_index.min(board.dock.len());
    board.dock.insert(dest, app);
    if board.dock.len() > MAX_DOCK_ITEMS {
        let evicted = board.dock.pop().expect("len > max");
        let dest_page = match from {
            ItemLocation::PageSlot { page, .. } | ItemLocation::FolderItem { page, .. } => page,
            ItemLocation::Dock { .. } => 0,
        };
        let dest_idx = board.pages.get(dest_page).map_or(0, |p| p.slots.len());
        push_slot_with_overflow(board, dest_page, dest_idx, Slot::App(evicted));
    }
    prune_empty_pages(board);
    true
}

pub fn move_from_dock(
    board: &mut Board,
    dock_index: usize,
    dest_page: usize,
    dest_slot: usize,
) -> bool {
    if dock_index >= board.dock.len() {
        return false;
    }
    let app = board.dock.remove(dock_index);
    push_slot_with_overflow(board, dest_page, dest_slot, Slot::App(app));
    prune_empty_pages(board);
    true
}

/// Pin an app to the Taskbar/Dock without removing it from its Desktop page or Bento folder.
/// Deduplicates by `dedup_key()` and respects `MAX_DOCK_ITEMS`.
pub fn pin_app_to_dock(board: &mut Board, item: AppItem) -> bool {
    let key = item.dedup_key();
    if board.dock.iter().any(|a| a.dedup_key() == key) {
        return false;
    }
    if board.dock.len() >= MAX_DOCK_ITEMS {
        return false;
    }
    board.dock.push(item);
    true
}

/// Remove a pinned app from `board.dock` by its `id` or `dedup_key()`, leaving Desktop slots intact.
pub fn unpin_from_dock_by_key(board: &mut Board, key_or_id: &str) -> bool {
    let lower = key_or_id.to_lowercase();
    let Some(idx) = board
        .dock
        .iter()
        .position(|a| a.id == key_or_id || a.dedup_key() == lower)
    else {
        return false;
    };
    board.dock.remove(idx);
    true
}

/// Reorder a pinned Taskbar/Dock item in place.
pub fn reorder_dock_pin(board: &mut Board, from: usize, to: usize) -> bool {
    if from >= board.dock.len() || to >= board.dock.len() || from == to {
        return false;
    }
    let item = board.dock.remove(from);
    board.dock.insert(to, item);
    true
}

pub fn remove_item(board: &mut Board, loc: ItemLocation) -> bool {
    let removed = match loc {
        ItemLocation::PageSlot { page, slot } => board
            .pages
            .get_mut(page)
            .filter(|p| slot < p.slots.len())
            .map(|p| {
                p.slots.remove(slot);
            })
            .is_some(),
        _ => take_app_item(board, loc).is_some(),
    };
    if removed {
        prune_empty_pages(board);
    }
    removed
}

pub fn rename_item(board: &mut Board, loc: ItemLocation, new_name: &str) -> bool {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    match loc {
        ItemLocation::PageSlot { page, slot } => {
            let Some(s) = board
                .pages
                .get_mut(page)
                .and_then(|p| p.slots.get_mut(slot))
            else {
                return false;
            };
            match s {
                Slot::App(a) => a.name = trimmed.to_string(),
                Slot::Folder(f) => f.name = trimmed.to_string(),
            }
            true
        }
        ItemLocation::FolderItem { page, folder, item } => {
            let Some(Slot::Folder(f)) = board
                .pages
                .get_mut(page)
                .and_then(|p| p.slots.get_mut(folder))
            else {
                return false;
            };
            let Some(a) = f.items.get_mut(item) else {
                return false;
            };
            a.name = trimmed.to_string();
            true
        }
        ItemLocation::Dock { index } => {
            let Some(a) = board.dock.get_mut(index) else {
                return false;
            };
            a.name = trimmed.to_string();
            true
        }
    }
}

pub fn rename_folder(board: &mut Board, page: usize, folder: usize, new_name: &str) -> bool {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(Slot::Folder(f)) = board
        .pages
        .get_mut(page)
        .and_then(|p| p.slots.get_mut(folder))
    else {
        return false;
    };
    f.name = trimmed.to_string();
    true
}

pub fn add_app(board: &mut Board, page: usize, item: AppItem) {
    ensure_page(board, page);
    let idx = board.pages[page].slots.len();
    push_slot_with_overflow(board, page, idx, Slot::App(item));
}

pub fn add_empty_page(board: &mut Board) -> usize {
    let idx = board.pages.len();
    let mut number = idx + 1;
    loop {
        let id = format!("page-{number}");
        if !board.pages.iter().any(|p| p.id == id) {
            board.pages.push(Page::new(id));
            break;
        }
        number += 1;
    }
    idx
}

pub fn find_slot_by_id(board: &Board, id: &str) -> Option<(usize, usize)> {
    for (pi, p) in board.pages.iter().enumerate() {
        for (si, s) in p.slots.iter().enumerate() {
            if s.id() == id {
                return Some((pi, si));
            }
        }
    }
    None
}

pub fn all_board_keys(board: &Board) -> HashSet<String> {
    let mut keys = HashSet::new();
    for a in &board.dock {
        keys.insert(a.dedup_key());
    }
    for p in &board.pages {
        for s in &p.slots {
            match s {
                Slot::App(a) => {
                    keys.insert(a.dedup_key());
                }
                Slot::Folder(f) => {
                    for a in &f.items {
                        keys.insert(a.dedup_key());
                    }
                }
            }
        }
    }
    keys
}

/// Automatically group a flat list of apps into readable Bento folder cards.
pub fn smart_group_apps(apps: Vec<AppItem>) -> Vec<FolderItem> {
    const CATEGORIES: [(&str, &[&str]); 7] = [
        (
            "Web & Browsers",
            &[
                "edge", "chrome", "firefox", "brave", "opera", "arc", "vivaldi", "browser",
                "safari",
            ],
        ),
        (
            "Dev & Tools",
            &[
                "code",
                "studio",
                "terminal",
                "powershell",
                "cmd",
                "command",
                "git",
                "python",
                "rust",
                "docker",
                "postman",
                "wsl",
                "node",
                "jetbrains",
                "intellij",
                "pycharm",
                "rider",
                "cursor",
                "vim",
                "neovim",
                "wireshark",
                "putty",
                "winscp",
            ],
        ),
        (
            "Communication",
            &[
                "discord",
                "slack",
                "teams",
                "zoom",
                "telegram",
                "wechat",
                "qq",
                "outlook",
                "mail",
                "thunderbird",
                "skype",
                "whatsapp",
                "signal",
            ],
        ),
        (
            "Media & Design",
            &[
                "spotify",
                "music",
                "vlc",
                "player",
                "video",
                "obs",
                "blender",
                "photoshop",
                "illustrator",
                "figma",
                "gimp",
                "premiere",
                "davinci",
                "audacity",
                "photos",
                "camera",
                "paint",
                "canva",
                "netflix",
                "twitch",
            ],
        ),
        (
            "Office & Notes",
            &[
                "word",
                "excel",
                "powerpoint",
                "onenote",
                "notion",
                "obsidian",
                "notepad",
                "typora",
                "pdf",
                "acrobat",
                "libreoffice",
                "wps",
                "todo",
                "calendar",
                "calculator",
                "calc",
                "sticky",
                "wordpad",
            ],
        ),
        (
            "Games",
            &[
                "steam",
                "epic",
                "xbox",
                "battle.net",
                "riot",
                "ubisoft",
                "origin",
                "gog",
                "minecraft",
                "genshin",
                "honkai",
                "valorant",
                "league",
                "game",
            ],
        ),
        (
            "System & Utilities",
            &[
                "settings",
                "control panel",
                "task manager",
                "explorer",
                "registry",
                "device",
                "disk",
                "resource",
                "services",
                "event viewer",
                "snip",
                "defender",
                "security",
                "store",
                "backup",
                "zip",
                "7-zip",
                "winrar",
                "everything",
                "powertoys",
                "nvidia",
                "amd",
                "intel",
            ],
        ),
    ];

    let mut buckets: Vec<(&'static str, Vec<AppItem>)> = CATEGORIES
        .iter()
        .map(|(name, _)| (*name, Vec::new()))
        .collect();
    let mut other: Vec<AppItem> = Vec::new();

    for app in apps {
        let hay = format!(
            "{} {}",
            app.name.to_lowercase(),
            app.target.display_summary().to_lowercase()
        );
        let mut matched = false;
        for (idx, (_, keywords)) in CATEGORIES.iter().enumerate() {
            if keywords.iter().any(|kw| hay.contains(kw)) {
                buckets[idx].1.push(app.clone());
                matched = true;
                break;
            }
        }
        if !matched {
            other.push(app);
        }
    }

    let mut folders = Vec::new();
    for (cat_name, mut items) in buckets {
        if items.is_empty() {
            continue;
        }
        items.sort_by_key(|a| a.name.to_lowercase());
        let size = if items.len() >= 7 {
            FolderSize::Wide
        } else {
            FolderSize::Medium
        };
        folders.push(FolderItem {
            id: make_id("folder", &format!("smart-{cat_name}")),
            name: cat_name.to_string(),
            size,
            items,
        });
    }

    if !other.is_empty() {
        other.sort_by_key(|a| a.name.to_lowercase());
        for (chunk_idx, chunk) in other.chunks(12).enumerate() {
            let name = if chunk_idx == 0 {
                "Apps".to_string()
            } else {
                format!("More Apps {}", chunk_idx + 1)
            };
            let size = if chunk.len() >= 9 {
                FolderSize::Large
            } else if chunk.len() >= 7 {
                FolderSize::Wide
            } else {
                FolderSize::Medium
            };
            folders.push(FolderItem {
                id: make_id("folder", &format!("smart-other-{chunk_idx}")),
                name,
                size,
                items: chunk.to_vec(),
            });
        }
    }

    folders
}

/// Reorganize all apps currently on pages into smart multi-folder Bento cards (preserving Dock).
pub fn regroup_board_into_folders(board: &mut Board) {
    let mut all_apps = Vec::new();
    let mut seen = HashSet::new();
    for a in &board.dock {
        seen.insert(a.dedup_key());
    }
    for p in board.pages.drain(..) {
        for s in p.slots {
            match s {
                Slot::App(a) => {
                    if seen.insert(a.dedup_key()) {
                        all_apps.push(a);
                    }
                }
                Slot::Folder(f) => {
                    for a in f.items {
                        if seen.insert(a.dedup_key()) {
                            all_apps.push(a);
                        }
                    }
                }
            }
        }
    }
    let folders = smart_group_apps(all_apps);
    board.pages.push(Page::new("page-1"));
    for folder in folders {
        let idx = board.pages.last().unwrap().slots.len();
        let last_p = board.pages.len() - 1;
        push_slot_with_overflow(board, last_p, idx, Slot::Folder(folder));
    }
    prune_empty_pages(board);
}

/// Populate a fresh board with discovered apps: up to 6 everyday apps go into Dock,
/// and the rest are grouped into multi-folder Bento cards so Page 1 fits far more apps.
pub fn populate_initial_board(board: &mut Board, discovered: Vec<AppItem>) {
    let has_any = !board.dock.is_empty() || board.pages.iter().any(|p| !p.slots.is_empty());
    if has_any || discovered.is_empty() {
        return;
    }

    let preferred = [
        "file explorer",
        "explorer",
        "microsoft edge",
        "google chrome",
        "firefox",
        "visual studio code",
        "windows terminal",
        "terminal",
        "settings",
        "notepad",
        "spotify",
        "discord",
        "steam",
    ];

    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for app in discovered {
        if seen.insert(app.dedup_key()) {
            unique.push(app);
        }
    }

    let mut dock_candidates = Vec::new();
    let mut rest = Vec::new();
    for app in unique {
        let lower = app.name.to_lowercase();
        let rank = preferred
            .iter()
            .position(|p| lower == *p || lower.contains(p));
        if let Some(r) = rank {
            dock_candidates.push((r, app));
        } else {
            rest.push(app);
        }
    }
    dock_candidates.sort_by_key(|(r, _)| *r);

    for (_, app) in dock_candidates {
        if board.dock.len() < 6 {
            board.dock.push(app);
        } else {
            rest.push(app);
        }
    }

    board.pages.clear();
    board.pages.push(Page::new("page-1"));
    if rest.is_empty() {
        return;
    }
    let folders = smart_group_apps(rest);
    for folder in folders {
        let last_p = board.pages.len() - 1;
        let idx = board.pages[last_p].slots.len();
        push_slot_with_overflow(board, last_p, idx, Slot::Folder(folder));
    }
    prune_empty_pages(board);
}
