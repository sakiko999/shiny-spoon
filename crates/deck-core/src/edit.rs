use crate::model::{
    make_id, AppItem, Board, FolderItem, ItemLocation, Page, Slot, MAX_DOCK_ITEMS,
};
use std::collections::HashSet;

pub fn ensure_page(board: &mut Board, page_idx: usize) {
    while board.pages.len() <= page_idx {
        let id = format!("page-{}", board.pages.len() + 1);
        board.pages.push(Page::new(id));
    }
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
        ItemLocation::FolderItem { page, folder, item } => match board.pages.get(page)?.slots.get(folder)? {
            Slot::Folder(f) => f.items.get(item),
            Slot::App(_) => None,
        },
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

    // Cascade overflow items to subsequent pages so no page exceeds grid capacity.
    let mut cur = page_idx;
    while board.pages[cur].slots.len() > cap {
        let overflow = board.pages[cur].slots.pop().expect("len > cap");
        cur += 1;
        ensure_page(board, cur);
        board.pages[cur].slots.insert(0, overflow);
    }
}

/// Take an `AppItem` out of `loc`. Returns `(item, Option<folder_dissolved_slot>)`.
/// Note: removing from a folder automatically dissolves the folder when 1 item remains!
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

/// Merge `from` app item with the app slot at `(target_page, target_slot)` to create a new folder.
/// Returns the new folder's `(page, slot)` index.
pub fn merge_into_folder(
    board: &mut Board,
    from: ItemLocation,
    target_page: usize,
    target_slot: usize,
    default_name: &str,
) -> Option<(usize, usize)> {
    if from == (ItemLocation::PageSlot { page: target_page, slot: target_slot }) {
        return None;
    }
    let target_id = match board.pages.get(target_page)?.slots.get(target_slot)? {
        Slot::App(a) => a.id.clone(),
        Slot::Folder(_) => return None,
    };

    let moving = take_app_item(board, from)?;
    // Find target slot by ID in case removing `from` shifted indices on the same page.
    let (tp, ts) = find_slot_by_id(board, &target_id)?;
    let Slot::App(target_app) = board.pages[tp].slots[ts].clone() else {
        push_slot_with_overflow(board, tp, ts, Slot::App(moving));
        return None;
    };
    let folder_id = make_id("folder", &format!("{}-{}", target_app.id, moving.id));
    let folder = FolderItem {
        id: folder_id,
        name: if default_name.is_empty() {
            "Folder".to_string()
        } else {
            default_name.to_string()
        },
        items: vec![target_app, moving],
    };
    board.pages[tp].slots[ts] = Slot::Folder(folder);
    prune_empty_pages(board);
    Some((tp, ts))
}

/// Insert `from` app item into an existing folder at `(target_page, target_slot)`.
pub fn insert_into_folder(
    board: &mut Board,
    from: ItemLocation,
    target_page: usize,
    target_slot: usize,
) -> Option<(usize, usize)> {
    if let ItemLocation::FolderItem { page, folder, .. } = from {
        if page == target_page && folder == target_slot {
            return Some((page, folder));
        }
    }
    let target_id = match board.pages.get(target_page)?.slots.get(target_slot)? {
        Slot::Folder(f) => f.id.clone(),
        Slot::App(_) => return None,
    };

    let moving = take_app_item(board, from)?;
    let (tp, ts) = find_slot_by_id(board, &target_id)?;
    if let Slot::Folder(f) = &mut board.pages[tp].slots[ts] {
        f.items.push(moving);
    }
    prune_empty_pages(board);
    Some((tp, ts))
}

pub fn reorder_in_folder(
    board: &mut Board,
    page: usize,
    folder: usize,
    from: usize,
    to: usize,
) -> bool {
    let Some(Slot::Folder(f)) = board.pages.get_mut(page).and_then(|p| p.slots.get_mut(folder))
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
            let Some(s) = board.pages.get_mut(page).and_then(|p| p.slots.get_mut(slot)) else {
                return false;
            };
            match s {
                Slot::App(a) => a.name = trimmed.to_string(),
                Slot::Folder(f) => f.name = trimmed.to_string(),
            }
            true
        }
        ItemLocation::FolderItem { page, folder, item } => {
            let Some(Slot::Folder(f)) =
                board.pages.get_mut(page).and_then(|p| p.slots.get_mut(folder))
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
    let Some(Slot::Folder(f)) = board.pages.get_mut(page).and_then(|p| p.slots.get_mut(folder))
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
    board.pages.push(Page::new(format!("page-{}", idx + 1)));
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

/// Populate a fresh board with discovered apps: picks up to 6 recognizable everyday apps for the dock,
/// then lays out the rest across pages respecting `settings.capacity()`.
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
        let rank = preferred.iter().position(|p| lower == *p || lower.contains(p));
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
    rest.sort_by_key(|a| a.name.to_lowercase());

    let cap = board.settings.capacity();
    board.pages.clear();
    if rest.is_empty() {
        board.pages.push(Page::new("page-1"));
        return;
    }
    for (pi, chunk) in rest.chunks(cap).enumerate() {
        let mut page = Page::new(format!("page-{}", pi + 1));
        for app in chunk {
            page.slots.push(Slot::App(app.clone()));
        }
        board.pages.push(page);
    }
}
