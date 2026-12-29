//! Commit a background selection only after both the renderer and profile
//! accept it. Source files and previously saved library copies are read-only.
use crate::{
    make_id, BackgroundConfig, BackgroundKind, BgQuality, Board, BuiltinPreset, CustomBackground,
    CustomBgType,
};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub enum BackgroundChange<'a> {
    Import {
        source: &'a Path,
        kind: CustomBgType,
    },
    Activate(BackgroundKind),
    Remove(String),
    Quality(BgQuality),
    ToggleParallax,
}

fn discard(path: &Path, mut message: String) -> String {
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            message.push_str(&format!(
                "\nCould not remove the unused copy {} ({error}).",
                path.display()
            ));
        }
    }
    message
}

fn copy_new(
    reader: &mut impl Read,
    dir: &Path,
    stem: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    for i in 0..1024 {
        let path = dir.join(format!("{stem}-{i}.{extension}"));
        let mut file = match File::create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        };
        let result = io::copy(reader, &mut file).and_then(|size| {
            if size == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "empty background",
                ));
            }
            file.sync_all()
        });
        drop(file);
        return result
            .map_err(|error| discard(&path, error.to_string()))
            .map(|_| path);
    }
    Err("No unused background filenames available.".into())
}

fn stage(source: &Path, dir: &Path, kind: CustomBgType) -> Result<CustomBackground, String> {
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    if CustomBgType::from_extension(extension) != Some(kind) {
        return Err(format!("Expected a supported {} file.", kind.label()));
    }
    let mut reader = File::open(source).map_err(|e| e.to_string())?;
    if !reader.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Background source must be a regular file.".into());
    }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = copy_new(&mut reader, dir, &format!("bg-{stamp}"), extension)?;
    let Some(path) = path.to_str() else {
        return Err(discard(
            &path,
            "Background path cannot be stored as UTF-8.".into(),
        ));
    };
    Ok(CustomBackground {
        id: make_id("bg", path),
        name: source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        kind,
        path: path.into(),
    })
}

/// The renderer reports synchronous errors. The persistence callback must
/// leave the old profile readable on failure, as save_board_with_backups does.
pub fn change_background(
    board: &mut Board,
    library: &Path,
    change: BackgroundChange<'_>,
    mut render: impl FnMut(&BackgroundConfig, BgQuality) -> Result<(), String>,
    save: impl FnOnce(&Board) -> Result<(), String>,
) -> Result<(), String> {
    let mut candidate = board.clone();
    let mut new_copy = None;
    // Removing an inactive library entry leaves playback uninterrupted.
    let preview = !matches!(&change, BackgroundChange::Remove(id)
        if board.background.active.custom_id()!=Some(id.as_str()));
    match change {
        BackgroundChange::Import { source, kind } => {
            let entry = stage(source, library, kind)?;
            if candidate
                .custom_backgrounds
                .iter()
                .any(|old| old.id == entry.id)
            {
                return Err(discard(
                    Path::new(&entry.path),
                    "Background ID is already in use.".into(),
                ));
            }
            new_copy = Some(PathBuf::from(&entry.path));
            candidate.background.active = entry.to_background_kind();
            candidate.custom_backgrounds.push(entry);
        }
        BackgroundChange::Activate(kind) => candidate.background.active = kind,
        BackgroundChange::Remove(id) => {
            let i = candidate
                .custom_backgrounds
                .iter()
                .position(|entry| entry.id == id)
                .ok_or("The background is no longer in the library.")?;
            candidate.custom_backgrounds.remove(i);
            // Old snapshots still reference this copy.
            if candidate.background.active.custom_id() == Some(id.as_str()) {
                candidate.background.active =
                    BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk);
            }
        }
        BackgroundChange::Quality(q) => candidate.settings.bg_quality = q,
        BackgroundChange::ToggleParallax => {
            candidate.background.parallax = !candidate.background.parallax
        }
    }
    let result = if preview {
        render(&candidate.background, candidate.settings.bg_quality)
    } else {
        Ok(())
    }
    .and_then(|()| save(&candidate));
    if let Err(mut reason) = result {
        if preview {
            if let Err(error) = render(&board.background, board.settings.bg_quality) {
                reason.push_str(&format!(
                    "\nCould not reload the previous background ({error})."
                ));
            }
        }
        if let Some(path) = new_copy {
            reason = discard(&path, reason);
        }
        return Err(reason);
    }
    *board = candidate;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Failed;
    impl Read for Failed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("copy interrupted"))
        }
    }

    #[test]
    fn partial_copy_and_filename_collision_never_damage_an_existing_asset() {
        let dir = std::env::temp_dir().join(format!("deck-copy-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let existing = dir.join("bg-0.png");
        fs::write(&existing, b"keep").unwrap();
        let mut reader = Cursor::new(b"partial").chain(Failed);
        let error = copy_new(&mut reader, &dir, "bg", "png").unwrap_err();
        assert!(error.contains("interrupted"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let next = copy_new(&mut Cursor::new(b"next"), &dir, "bg", "png").unwrap();
        assert_eq!(fs::read(existing).unwrap(), b"keep");
        assert_eq!(fs::read(next).unwrap(), b"next");
        fs::remove_dir_all(dir).unwrap();
    }
}
