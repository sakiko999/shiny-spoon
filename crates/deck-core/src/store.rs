use crate::model::{Board, HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use std::fs;
use std::path::Path;

pub fn load_board(path: &Path) -> Board {
    let Ok(bytes) = fs::read_to_string(path) else {
        return Board::default();
    };
    let mut board: Board = match serde_json::from_str(&bytes) {
        Ok(b) => b,
        Err(_) => return Board::default(),
    };
    board.settings.sanitize();
    if board.pages.is_empty() {
        board.pages.push(crate::model::Page::new("page-1"));
    }
    board
}

/// Atomic save: write to `.tmp` sibling and rename over the target file.
pub fn save_board(path: &Path, board: &Board) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(board)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, json)?;
    if path.exists() {
        // On Windows, rename over an existing file can fail in some cases; remove old only after tmp is written.
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
}

pub fn format_hotkey(h: HotkeySpec) -> String {
    let mut parts = Vec::new();
    if h.modifiers & MOD_WIN != 0 {
        parts.push("Win".to_string());
    }
    if h.modifiers & MOD_CONTROL != 0 {
        parts.push("Ctrl".to_string());
    }
    if h.modifiers & MOD_ALT != 0 {
        parts.push("Alt".to_string());
    }
    if h.modifiers & MOD_SHIFT != 0 {
        parts.push("Shift".to_string());
    }
    parts.push(vk_label(h.vk));
    parts.join(" + ")
}

fn vk_label(vk: u32) -> String {
    match vk {
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x1B => "Esc".into(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0xC0 => "`".into(),
        _ => format!("VK_{vk:02X}"),
    }
}
