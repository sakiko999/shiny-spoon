use crate::model::{Board, HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Only a missing layout means first launch. Callers must not write defaults
/// back over an unreadable layout or a schema from a newer application.
pub fn load_board(path: &Path) -> io::Result<Board> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Board::default()),
        Err(error) => return Err(error),
    };
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    // Board's serde defaults otherwise turn an unrelated object into an empty layout.
    let document: serde_json::Value = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !document
        .get("pages")
        .is_some_and(serde_json::Value::is_array)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing layout pages",
        ));
    }
    let mut board: Board = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !(1..=crate::BOARD_VERSION).contains(&board.version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported layout version {}", board.version),
        ));
    }
    board.settings.sanitize();
    if board.pages.is_empty() {
        board.pages.push(crate::model::Page::new("page-1"));
    }
    Ok(board)
}

/// Create a sibling exclusively, flush it, then replace the destination in one rename.
/// No remove-then-rename fallback. This does not guarantee power-loss durability
/// of the parent directory or provide locking between independent writers.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, bytes, |from, to| fs::rename(from, to))
}

fn replace_with(
    path: &Path,
    bytes: &[u8],
    replace: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    loop {
        let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), id));
        if tmp == path {
            continue;
        }
        let mut file = match fs::File::create_new(&tmp) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = result.and_then(|()| replace(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        return result;
    }
}

pub fn save_board(path: &Path, board: &Board) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(board)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_atomic(path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_replace_leaves_previous_file_intact() {
        let dir = std::env::temp_dir().join(format!("deck-replace-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("board.json");
        fs::write(&path, b"old").unwrap();
        let error = replace_with(&path, b"new", |tmp, dest| {
            assert_eq!(fs::read(tmp).unwrap(), b"new");
            assert_eq!(fs::read(dest).unwrap(), b"old");
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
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
