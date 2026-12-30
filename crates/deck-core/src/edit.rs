use crate::layout::pack_page_slots;
use crate::model::{
    make_id, AppItem, Board, FolderItem, FolderSize, ItemLocation, Page, Slot, MAX_DOCK_ITEMS,
};
use std::collections::{HashSet, VecDeque};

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
    ensure_page(board, page_idx);
    let idx = slot_idx.min(board.pages[page_idx].slots.len());
    board.pages[page_idx].slots.insert(idx, slot);
    reflow_from(board, page_idx);
}

/// Keep each page's longest fitting prefix. A larger card can displace several
/// slots and can leave unusable holes even when total cell counts would fit.
/// Never pull later content into a preceding page just to fill those holes.
fn reflow_from(board: &mut Board, mut page: usize) -> usize {
    let cols = board.settings.cols.clamp(4, 12);
    let rows = board.settings.rows.clamp(3, 8);
    let capacity = cols * rows;
    let mut carry = VecDeque::new();
    loop {
        ensure_page(board, page);
        let slots = &mut board.pages[page].slots;
        if !carry.is_empty() {
            carry.extend(slots.drain(..));
            slots.extend(carry.drain(..capacity.min(carry.len())));
        }
        // A page holds at most one slot per cell. Bound the packing work even
        // when opening a long page built for a different grid.
        let candidates = &slots[..capacity.min(slots.len())];
        let keep = pack_page_slots(candidates, cols, rows)
            .iter()
            .take_while(|p| p.row + p.span_h <= rows)
            .count();
        // All supported cards fit by themselves on the minimum 4 x 3 grid.
        debug_assert!(keep > 0 || slots.is_empty());
        for slot in slots.drain(keep..).rev() {
            carry.push_front(slot);
        }
        if carry.is_empty() {
            return page;
        }
        page += 1;
    }
}

/// Reconcile a changed grid while preserving the order of every item and
/// keeping existing page boundaries wherever the original content still fits.
pub fn reflow_pages(board: &mut Board) {
    let mut page = 0;
    while page < board.pages.len() {
        page = reflow_from(board, page) + 1;
    }
}

// Reflow preserves flattened slot order, including duplicate imported IDs.
fn ordinal(board: &Board, page: usize, slot: usize) -> Option<usize> {
    board.pages.get(page)?.slots.get(slot)?;
    Some(
        board.pages[..page]
            .iter()
            .map(|p| p.slots.len())
            .sum::<usize>()
            + slot,
    )
}

fn position(board: &Board, mut ordinal: usize) -> Option<(usize, usize)> {
    for (page, p) in board.pages.iter().enumerate() {
        if ordinal < p.slots.len() {
            return Some((page, ordinal));
        }
        ordinal -= p.slots.len();
    }
    None
}

/// Return the page containing the first item visible before the grid change.
pub fn change_grid(board: &mut Board, page: usize, cols: usize, rows: usize) -> usize {
    let focus = ordinal(board, page, 0);
    board.settings.cols = cols.clamp(4, 12);
    board.settings.rows = rows.clamp(3, 8);
    reflow_pages(board);
    focus
        .and_then(|i| position(board, i))
        .map_or_else(|| page.min(board.pages.len().saturating_sub(1)), |(p, _)| p)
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

/// Drop into a gap measured on the pre-drag board. The one-past-last page
/// is a preview until we have a valid source. Return the final coordinates
/// after any cascading overflow and elimination of empty pages.
pub fn drop_into_page(
    board: &mut Board,
    from: ItemLocation,
    page: usize,
    gap: usize,
) -> Option<(usize, usize)> {
    if page > board.pages.len() {
        return None;
    }
    let len = board.pages.get(page).map_or(0, |p| p.slots.len());
    let mut index = gap.min(len);
    let moving = match from {
        ItemLocation::PageSlot { page: source, slot } => {
            let p = board.pages.get_mut(source)?;
            if slot >= p.slots.len() {
                return None;
            }
            if source == page {
                index -= usize::from(slot < index);
                if index == slot {
                    return None;
                }
            }
            p.slots.remove(slot)
        }
        ItemLocation::FolderItem {
            page: source,
            folder,
            ..
        } => {
            let child = take_app_item(board, from)?;
            // Extracting the last item deletes its card. A two-item card
            // instead turns into a loose slot and keeps its place.
            if source == page && folder < index && board.pages[page].slots.len() < len {
                index -= 1;
            }
            Slot::App(child)
        }
        ItemLocation::Dock { .. } => Slot::App(take_app_item(board, from)?),
    };
    let rank = board.pages[..page]
        .iter()
        .map(|p| p.slots.len())
        .sum::<usize>()
        + index;
    push_slot_with_overflow(board, page, index, moving);
    prune_empty_pages(board);
    position(board, rank)
}

pub fn move_slot(
    board: &mut Board,
    from_page: usize,
    from_idx: usize,
    to_page: usize,
    to_idx: usize,
) -> bool {
    drop_into_page(
        board,
        ItemLocation::PageSlot {
            page: from_page,
            slot: from_idx,
        },
        to_page,
        to_idx,
    )
    .is_some()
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
    reflow_from(board, target_page);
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
    drop_into_page(
        board,
        ItemLocation::FolderItem { page, folder, item },
        dest_page,
        dest_slot,
    )
    .is_some()
}

pub fn set_folder_size(board: &mut Board, page: usize, slot: usize, size: FolderSize) -> bool {
    resize_folder(board, page, slot, size).is_some()
}

/// Resize a card and return its actual location, including a possible page break.
pub fn resize_folder(
    board: &mut Board,
    page: usize,
    slot: usize,
    size: FolderSize,
) -> Option<(usize, usize)> {
    let focus = ordinal(board, page, slot)?;
    let Slot::Folder(f) = &mut board.pages[page].slots[slot] else {
        return None;
    };
    if f.size == size {
        return None;
    }
    f.size = size;
    reflow_from(board, page);
    position(board, focus)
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

    // Validate before removing an item, which may dissolve its source
    // folder. An append past a full dock would evict the same item.
    let dest = dock_index.min(board.dock.len());
    if dest >= MAX_DOCK_ITEMS {
        return false;
    }
    let Some(source) = get_app(board, from) else {
        return false;
    };
    let key = source.dedup_key();
    if board.dock.iter().any(|pin| pin.dedup_key() == key) {
        return false;
    }
    let Some(app) = take_app_item(board, from) else {
        return false;
    };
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
    drop_into_page(
        board,
        ItemLocation::Dock { index: dock_index },
        dest_page,
        dest_slot,
    )
    .is_some()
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
    let mut found = board.dock.iter().enumerate().filter(|(_, a)| {
        let key = a.dedup_key();
        a.id == key_or_id
            || key == key_or_id
            || (key.starts_with("exe:") || key.starts_with("dir:") || key.starts_with("aumid:"))
                && key == lower
    });
    let Some((idx, _)) = found.next() else {
        return false;
    };
    // Older profiles can have duplicate IDs or IDs equal to another item's
    // key. A caller without an exact pin location must not pick arbitrarily.
    if found.next().is_some() {
        return false;
    }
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

/// A taskbar operation can reorder or unpin entries while an editor is open.
/// IDs alone cannot identify a particular copy of an app. Check the selected
/// slot and its parent before committing. For a folder child, also protect
/// the containing card, which can dissolve on removal.
#[derive(Clone, Debug, PartialEq)]
pub struct EditTarget {
    location: ItemLocation,
    page_id: Option<String>,
    original: Slot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    Changed,
    EmptyName,
}

impl EditTarget {
    pub fn capture(board: &Board, location: ItemLocation) -> Option<Self> {
        let (page_id, original) = match location {
            ItemLocation::Dock { index } => (None, Slot::App(board.dock.get(index)?.clone())),
            ItemLocation::PageSlot { page, slot } => {
                let page = board.pages.get(page)?;
                (Some(page.id.clone()), page.slots.get(slot)?.clone())
            }
            ItemLocation::FolderItem { page, folder, .. } => {
                get_app(board, location)?;
                let page = board.pages.get(page)?;
                (Some(page.id.clone()), page.slots.get(folder)?.clone())
            }
        };
        Some(Self {
            location,
            page_id,
            original,
        })
    }

    fn current(&self, board: &Board) -> bool {
        match self.location {
            ItemLocation::Dock { index } => {
                matches!(&self.original,Slot::App(app) if board.dock.get(index)==Some(app))
            }
            ItemLocation::PageSlot { page, slot }
            | ItemLocation::FolderItem {
                page, folder: slot, ..
            } => board.pages.get(page).is_some_and(|p| {
                self.page_id.as_ref() == Some(&p.id) && p.slots.get(slot) == Some(&self.original)
            }),
        }
    }

    pub fn save(
        &self,
        board: &mut Board,
        name: &str,
        icon_path: Option<String>,
    ) -> Result<ItemLocation, EditError> {
        if !self.current(board) {
            return Err(EditError::Changed);
        }
        if name.trim().is_empty() {
            return Err(EditError::EmptyName);
        }
        if !rename_item(board, self.location, name) {
            return Err(EditError::Changed);
        }
        if let Some(app) = get_app_mut(board, self.location) {
            app.icon_path = icon_path;
        }
        Ok(self.location)
    }

    pub fn remove(&self, board: &mut Board) -> bool {
        self.current(board) && remove_item(board, self.location)
    }
}

fn get_app_mut(board: &mut Board, loc: ItemLocation) -> Option<&mut AppItem> {
    match loc {
        ItemLocation::PageSlot { page, slot } => {
            match board.pages.get_mut(page)?.slots.get_mut(slot)? {
                Slot::App(app) => Some(app),
                Slot::Folder(_) => None,
            }
        }
        ItemLocation::FolderItem { page, folder, item } => {
            match board.pages.get_mut(page)?.slots.get_mut(folder)? {
                Slot::Folder(f) => f.items.get_mut(item),
                Slot::App(_) => None,
            }
        }
        ItemLocation::Dock { index } => board.dock.get_mut(index),
    }
}

pub fn rename_item(board: &mut Board, loc: ItemLocation, new_name: &str) -> bool {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(app) = get_app_mut(board, loc) {
        app.name = trimmed.to_owned();
        true
    } else if let ItemLocation::PageSlot { page, slot } = loc {
        rename_folder(board, page, slot, trimmed)
    } else {
        false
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
    add_apps(board, page, [item]);
}

/// Append one drop in its original order, before the next page's existing
/// contents. Reflowing after each file would prepend later files to earlier
/// overflow. Return the first new location even when all IDs are identical.
pub fn add_apps(
    board: &mut Board,
    page: usize,
    items: impl IntoIterator<Item = AppItem>,
) -> Option<(usize, usize)> {
    if page > board.pages.len() {
        return None;
    }
    let mut items = items.into_iter().peekable();
    items.peek()?;
    ensure_page(board, page);
    let slots = &mut board.pages[page].slots;
    let start = slots.len();
    slots.extend(items.map(Slot::App));
    let first = ordinal(board, page, start)?;
    reflow_from(board, page);
    position(board, first)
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
        if let Some(index) = CATEGORIES
            .iter()
            .position(|(_, words)| words.iter().any(|word| hay.contains(word)))
        {
            buckets[index].1.push(app);
        } else {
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

fn append_folder(board: &mut Board, folder: FolderItem) {
    let last = board.pages.len() - 1;
    let index = board.pages[last].slots.len();
    push_slot_with_overflow(board, last, index, Slot::Folder(folder));
}

/// Reorganize all apps currently on pages into smart multi-folder Bento cards (preserving Dock).
pub fn regroup_board_into_folders(board: &mut Board) {
    let mut apps = Vec::new();
    let mut empty_cards = Vec::new();
    // Existing entries can be distinct shortcuts with user names and icons
    // even when they launch the same target. Only discovery deduplicates.
    for slot in board.pages.drain(..).flat_map(|page| page.slots) {
        match slot {
            Slot::App(app) => apps.push(app),
            Slot::Folder(folder) if folder.items.is_empty() => empty_cards.push(folder),
            Slot::Folder(folder) => apps.extend(folder.items),
        }
    }
    board.pages.push(Page::new("page-1"));
    for folder in empty_cards {
        append_folder(board, folder);
    }
    for mut folder in smart_group_apps(apps) {
        if find_slot_by_id(board, &folder.id).is_some() {
            folder.id = unique_folder_id(board, &folder.id);
        }
        append_folder(board, folder);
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
        append_folder(board, folder);
    }
    prune_empty_pages(board);
}

/// Transient history of layout edits only. Hotkeys, theme, playback and
/// startup settings have independent side effects and never travel in time.
pub struct EditHistory {
    states: VecDeque<(Box<[u8]>, usize)>,
    cursor: usize,
}

impl EditHistory {
    const MAX_BYTES: usize = 8 * 1024 * 1024;
    const MAX_STATES: usize = 33;

    pub fn new(board: &Board) -> Self {
        let mut history = Self {
            states: VecDeque::new(),
            cursor: 0,
        };
        history.record(board, 0);
        history
    }

    fn capture(board: &Board) -> Option<Box<[u8]>> {
        let snapshot = (
            &board.pages,
            &board.dock,
            board.settings.cols,
            board.settings.rows,
        );
        let data = serde_json::to_vec(&snapshot).ok()?;
        (data.len() <= Self::MAX_BYTES).then(|| data.into_boxed_slice())
    }

    /// Call once per completed gesture. A no-op save must preserve redo.
    pub fn record(&mut self, board: &Board, page: usize) {
        let Some(snapshot) = Self::capture(board) else {
            self.states.clear();
            self.cursor = 0;
            return;
        };
        let page = page.min(board.pages.len().saturating_sub(1));
        if let Some((current, view)) = self.states.get_mut(self.cursor) {
            if *current == snapshot {
                *view = page;
                return;
            }
        }
        self.states.truncate(self.cursor + 1);
        self.states.push_back((snapshot, page));
        let mut bytes: usize = self.states.iter().map(|state| state.0.len()).sum();
        while self.states.len() > Self::MAX_STATES || bytes > Self::MAX_BYTES {
            bytes -= self.states.pop_front().unwrap().0.len();
        }
        self.cursor = self.states.len() - 1;
    }

    fn restore(&mut self, board: &mut Board, index: usize) -> Option<usize> {
        let (bytes, page) = self.states.get(index)?;
        if Self::capture(board)? != self.states.get(self.cursor)?.0 {
            return None;
        }
        let (pages, dock, cols, rows) = serde_json::from_slice(bytes).ok()?;
        board.pages = pages;
        board.dock = dock;
        board.settings.cols = cols;
        board.settings.rows = rows;
        self.cursor = index;
        Some(*page)
    }

    pub fn undo(&mut self, board: &mut Board) -> Option<usize> {
        self.restore(board, self.cursor.checked_sub(1)?)
    }

    pub fn redo(&mut self, board: &mut Board) -> Option<usize> {
        self.restore(board, self.cursor + 1)
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::{AppTarget, ThemeMode};

    fn app(name: &str) -> AppItem {
        AppItem {
            id: "reused".into(),
            name: name.into(),
            target: AppTarget::ShellApp { aumid: name.into() },
            icon_path: None,
            accent_hex: None,
        }
    }

    #[test]
    fn undo_and_redo_preserve_exact_positions_after_merge_move_and_split() {
        let mut board = Board::default();
        board.pages[0].slots = ["One", "Two", "Three"]
            .map(|name| Slot::App(app(name)))
            .into();
        let mut history = EditHistory::new(&board);
        let mut states = vec![board.clone()];
        let (p, f) = merge_into_folder(
            &mut board,
            ItemLocation::PageSlot { page: 0, slot: 1 },
            0,
            0,
            "组",
        )
        .unwrap();
        history.record(&board, p);
        states.push(board.clone());
        assert!(extract_from_folder(&mut board, p, f, 0, 0, 2));
        history.record(&board, 0);
        states.push(board.clone());
        assert!(move_to_dock(
            &mut board,
            ItemLocation::PageSlot { page: 0, slot: 0 },
            0
        ));
        history.record(&board, 0);
        states.push(board.clone());
        let next = add_empty_page(&mut board);
        change_grid(&mut board, next, 5, 4);
        history.record(&board, next);
        states.push(board.clone());
        for state in states.iter().rev().skip(1) {
            assert!(history.undo(&mut board).is_some());
            assert_eq!(&board, state);
            history.record(&board, 0);
        }
        assert_eq!(history.undo(&mut board), None);
        for state in states.iter().skip(1) {
            assert!(history.redo(&mut board).is_some());
            assert_eq!(&board, state);
        }
        assert_eq!(history.redo(&mut board), None);
    }

    #[test]
    fn history_does_not_roll_back_appearance_or_overwrite_unknown_changes() {
        let mut board = Board::default();
        let mut h = EditHistory::new(&board);
        board.dock.push(app("First"));
        h.record(&board, 0);
        board.settings.theme = ThemeMode::Light;
        board.background.dim_opacity = 0.6;
        h.record(&board, 0);
        assert_eq!(h.undo(&mut board), Some(0));
        assert!(board.dock.is_empty());
        assert_eq!(board.settings.theme, ThemeMode::Light);
        assert_eq!(board.background.dim_opacity, 0.6);
        board.dock.push(app("Branch"));
        h.record(&board, 0);
        assert_eq!(h.redo(&mut board), None);
        board.dock.push(app("Unknown"));
        let before = board.clone();
        assert_eq!(h.undo(&mut board), None);
        assert_eq!(board, before);
    }

    #[test]
    fn history_is_bounded_and_never_jumps_across_an_oversized_state() {
        let mut board = Board::default();
        let mut h = EditHistory::new(&board);
        for i in 0..100 {
            board.pages[0].id = i.to_string();
            h.record(&board, 999);
        }
        let mut n = 0;
        while h.undo(&mut board).is_some() {
            n += 1;
        }
        assert_eq!(n, 32);
        board.pages[0].id = "a".repeat(EditHistory::MAX_BYTES + 1);
        h.record(&board, 0);
        board.pages[0].id = "small".into();
        h.record(&board, 0);
        assert_eq!(h.undo(&mut board), None);
        assert_eq!(h.redo(&mut board), None);
    }
}
