use crate::model::{Board, HotkeySpec, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn backups(path: &Path) -> [PathBuf; 3] {
    [1, 2, 3].map(|index| sibling(path, &format!(".{index}.bak")))
}

pub(crate) fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A recovery copy is evidence of prior use even if a crash left it
/// incomplete. A writer retrying its own first save can ignore its copy.
pub(crate) fn unsaved_count(path: &Path, own_copy: Option<&Path>) -> io::Result<usize> {
    let root = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let files = match fs::read_dir(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        result => result?,
    };
    let prefix = sibling(path, ".unsaved.");
    let prefix = prefix.file_name().unwrap_or_default().as_encoded_bytes();
    let mut count = 0;
    for entry in files {
        let file = entry?;
        let name = file.file_name();
        if own_copy.and_then(Path::file_name) == Some(name.as_os_str()) {
            continue;
        }
        let Some((base, suffix)) = name.as_encoded_bytes().split_at_checked(prefix.len()) else {
            continue;
        };
        let same = base == prefix || (cfg!(windows) && base.eq_ignore_ascii_case(prefix));
        if same
            && suffix.iter().all(u8::is_ascii_digit)
            && std::str::from_utf8(suffix)
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|n| n > 0)
            && file.file_type()?.is_file()
        {
            count += 1;
        }
    }
    Ok(count)
}

fn read_primary(path: &Path, own_copy: Option<&Path>) -> io::Result<Option<Vec<u8>>> {
    let bytes = read_optional(path)?;
    if bytes.is_none() {
        for backup in backups(path) {
            if backup.try_exists()? {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "layout missing, backups available. Run smoothdeck --recover-layout",
                ));
            }
        }
        if unsaved_count(path, own_copy)? > 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound,
                "The layout is missing, but unsaved copies remain. Back up the profile and inspect the numbered .unsaved files before choosing a layout."));
        }
    }
    Ok(bytes)
}

/// Only a missing layout without any history means first launch.
pub fn load_board(path: &Path) -> io::Result<Board> {
    Ok(load_existing_board(path)?.unwrap_or_default())
}

/// Distinguish first launch from an intentionally empty desktop.
pub fn load_existing_board(path: &Path) -> io::Result<Option<Board>> {
    read_primary(path, None)?
        .as_deref()
        .map(decode_board)
        .transpose()
}

// serde_json can round a finite f64 to an infinite f32 when decoding and
// writes nonfinite floats as null. Reject both before sanitizing or rotating.
fn check_floats(board: &Board, kind: io::ErrorKind) -> io::Result<()> {
    if !board.settings.icon_size.is_finite()
        || !board.settings.ui_scale.is_finite()
        || !board.background.dim_opacity.is_finite()
    {
        return Err(io::Error::new(kind, "nonfinite layout setting"));
    }
    Ok(())
}

pub(crate) fn decode_board(bytes: &[u8]) -> io::Result<Board> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    // Board's serde defaults otherwise turn an unrelated object into an empty layout.
    let document: serde_json::Value = serde_json::from_slice(bytes).map_err(invalid)?;
    if !document
        .get("pages")
        .is_some_and(serde_json::Value::is_array)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing layout pages",
        ));
    }
    let mut board: Board = serde_json::from_slice(bytes).map_err(invalid)?;
    if !(1..=crate::BOARD_VERSION).contains(&board.version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported layout version {}", board.version),
        ));
    }
    check_floats(&board, io::ErrorKind::InvalidData)?;
    board.migrate_layout(&document);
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

fn encode_board(board: &Board) -> io::Result<Vec<u8>> {
    if !(1..=crate::BOARD_VERSION).contains(&board.version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported layout version",
        ));
    }
    check_floats(board, io::ErrorKind::InvalidInput)?;
    serde_json::to_vec_pretty(board).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Atomic single-file export. The desktop keeps a BoardFile for the entire editing session.
pub fn save_board(path: &Path, board: &Board) -> io::Result<()> {
    write_atomic(path, &encode_board(board)?)
}

/// A loaded profile keeps its exact last committed bytes. The instance mutex
/// covers cooperating writers. These checks also catch out-of-band changes
/// between edits, but cannot exclude a write racing the final rename.
pub struct BoardFile {
    path: PathBuf,
    baseline: Option<Vec<u8>>,
    pending: Option<PathBuf>,
}

impl BoardFile {
    pub fn open(path: &Path) -> io::Result<(Self, Option<Board>)> {
        let baseline = read_primary(path, None)?;
        let board = baseline.as_deref().map(decode_board).transpose()?;
        Ok((
            Self {
                path: path.to_owned(),
                baseline,
                pending: None,
            },
            board,
        ))
    }

    fn check_current(&self) -> io::Result<()> {
        if read_primary(&self.path, self.pending.as_deref())? != self.baseline {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists,
                "The layout changed outside SmoothDeck. Local edits are unsaved. Back up the profile, close SmoothDeck and reopen to load the file on disk."));
        }
        Ok(())
    }

    pub fn save(&mut self, board: &Board) -> io::Result<()> {
        let next = encode_board(board)?;
        if self.baseline.as_ref() == Some(&next) {
            self.check_current()?;
            self.pending = None;
            return Ok(());
        }
        replace_with(&self.path, &next, |from, to| {
            // Check after staging and before touching any backup.
            self.check_current()?;
            if let Some(previous) = &self.baseline {
                rotate(&self.path, previous)?;
                self.check_current()?;
            }
            fs::rename(from, to)
        })?;
        self.baseline = Some(next);
        self.pending = None;
        Ok(())
    }

    /// Keep uncommitted edits out of the automatic backup chain. Never
    /// overwrite a user-modified snapshot, even within the same session.
    pub fn preserve_unsaved(&mut self, board: &Board) -> io::Result<PathBuf> {
        let bytes = encode_board(board)?;
        if let Some(path) = &self.pending {
            if fs::read(path).is_ok_and(|previous| previous == bytes) {
                return Ok(path.clone());
            }
        }
        let path = archive_unique(&self.path, "unsaved", &bytes)?;
        self.pending = Some(path.clone());
        Ok(path)
    }

    /// Call on normal exit only when an earlier edit is still unsaved.
    pub fn finish_unsaved(&mut self, board: &Board) -> io::Result<Option<PathBuf>> {
        if self.save(board).is_ok() {
            Ok(None)
        } else {
            self.preserve_unsaved(board).map(Some)
        }
    }
}

/// One-off save. Long-lived editors should keep a BoardFile from load to exit.
pub fn save_board_with_backups(path: &Path, board: &Board) -> io::Result<()> {
    BoardFile::open(path)?.0.save(board)
}

fn rotate(path: &Path, previous: &[u8]) -> io::Result<()> {
    let [latest, middle, oldest] = backups(path);
    let first = read_optional(&latest)?;
    // A retry after a failed commit may already have a backup of this
    // exact primary. Don't evict another known-good generation.
    if first.as_deref() != Some(previous) {
        if let Some(first) = first.filter(|bytes| decode_board(bytes).is_ok()) {
            // Move old snapshots by rename rather than serializing and
            // flushing them again on the UI thread. Never promote bad data.
            if let Some(second) = read_optional(&middle)? {
                if second != first && second != previous && decode_board(&second).is_ok() {
                    fs::rename(&middle, &oldest)?;
                }
            }
            fs::rename(&latest, &middle)?;
        }
        write_atomic(&latest, previous)?;
    }
    Ok(())
}

/// Check the schema independently of fields this build cannot decode.
pub(crate) fn layout_version(bytes: &[u8]) -> Option<u64> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()?
        .get("version")?
        .as_u64()
}

/// Explicit recovery only. Preserve the damaged primary and refuse to downgrade
/// a newer schema, even when its nested fields cannot be decoded by this build.
pub fn restore_board_backup(path: &Path) -> io::Result<PathBuf> {
    let current = read_optional(path)?;
    if let Some(bytes) = &current {
        if decode_board(bytes).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "current layout is valid",
            ));
        }
        if layout_version(bytes).is_some_and(|v| v > crate::BOARD_VERSION as u64) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "layout belongs to a newer version",
            ));
        }
    }

    for backup in backups(path) {
        let Some(bytes) = read_optional(&backup)? else {
            continue;
        };
        if decode_board(&bytes).is_err() {
            continue;
        }
        if let Some(damaged) = &current {
            archive_unique(path, "damaged", damaged)?;
        }
        commit_recovery(path, current.as_deref(), &backup, &bytes)?;
        return Ok(backup);
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no valid layout backup found",
    ))
}

fn commit_recovery(
    path: &Path,
    baseline: Option<&[u8]>,
    backup: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    replace_with(path, bytes, |staged, dest| {
        // Recovery can spend time reading backups, archiving damage and
        // flushing the staged file. Recheck the destination last, just as
        // in BoardFile::save. The profile lock cannot exclude a sync tool.
        if read_optional(backup)?.as_deref() != Some(bytes)
            || read_optional(dest)?.as_deref() != baseline
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Layout or backup changed during recovery. Check the profile and retry.",
            ));
        }
        fs::rename(staged, dest)
    })
}

fn archive_unique(path: &Path, label: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    for index in 1u64.. {
        let archive = sibling(path, &format!(".{label}.{index}"));
        let mut file = match fs::File::create_new(&archive) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(archive);
            return Err(error);
        }
        return Ok(archive);
    }
    unreachable!()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_commit_rechecks_primary_and_selected_backup() {
        let dir = std::env::temp_dir().join(format!("deck-restore-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("board.json");
        let backup = backups(&path)[0].clone();
        let archive = sibling(&path, ".damaged.1");
        let damaged = b"broken".as_slice();
        let chosen = br#"{"version":2,"pages":[{"id":"old"}]}"#.as_slice();
        let valid = br#"{"version":2,"pages":[{"id":"new"}]}"#.as_slice();
        let future = br#"{"version":99,"next":true}"#.as_slice();
        fs::write(&archive, damaged).unwrap();

        // Simulate changes after selection, without timing-dependent threads.
        for (baseline, primary_now, backup_now) in [
            (None, Some(valid), Some(chosen)),
            (Some(damaged), Some(valid), Some(chosen)),
            (Some(damaged), Some(future), Some(chosen)),
            (Some(damaged), None, Some(chosen)),
            (Some(damaged), Some(b"edited".as_slice()), Some(chosen)),
            (Some(damaged), Some(damaged), Some(valid)),
            (None, None, None),
        ] {
            for (file, content) in [(&path, primary_now), (&backup, backup_now)] {
                if let Some(bytes) = content {
                    fs::write(file, bytes).unwrap();
                } else if file.exists() {
                    fs::remove_file(file).unwrap();
                }
            }
            let error = commit_recovery(&path, baseline, &backup, chosen).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(read_optional(&path).unwrap().as_deref(), primary_now);
            assert_eq!(read_optional(&backup).unwrap().as_deref(), backup_now);
            assert_eq!(fs::read(&archive).unwrap(), damaged);
            assert_eq!(
                fs::read_dir(&dir).unwrap().count(),
                1 + usize::from(primary_now.is_some()) + usize::from(backup_now.is_some())
            );
        }
        fs::create_dir(&backup).unwrap();
        assert!(commit_recovery(&path, None, &backup, chosen).is_err());
        assert!(!path.exists());
        assert!(backup.is_dir());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir(&backup).unwrap();
        fs::write(&backup, chosen).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(commit_recovery(&path, None, &backup, chosen).is_err());
        assert!(path.is_dir());
        assert_eq!(fs::read(&backup).unwrap(), chosen);
        assert_eq!(fs::read(&archive).unwrap(), damaged);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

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
