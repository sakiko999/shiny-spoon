//! Shared tray and CLI operations. A caller must own the profile guard
//! before changing a document or exporting into a new file.
use deck_core::theme::{Theme, ThemeFile};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileAction {
    Import(PathBuf),
    Export(PathBuf),
    Restore,
    Reset,
}

pub fn export_destination(path: &Path) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let base = name.split('.').next().unwrap_or_default().trim_end();
    let device = matches!(base, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["lpt", "com"].iter().any(|prefix| {
            base.strip_prefix(prefix)
                .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())
        });
    let prefix = matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(_))
    );
    if device
        || (prefix && !path.is_absolute())
        || path.as_os_str().to_string_lossy().starts_with(r"\\.\")
        || !name.ends_with(".json")
        || name.contains(':')
        || matches!(
            name.as_str(),
            "board.json"
                | "theme-state.json"
                | "display_views.json"
                | "workspace-state.json"
                | "cards-state.json"
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a new .json file outside the profile's reserved files",
        ));
    }
    Ok(())
}

pub fn theme(root: &Path, action: &FileAction) -> io::Result<Theme> {
    let mut state = ThemeFile::open(&root.join("theme-state.json"))?;
    match action {
        FileAction::Import(path) => state.import(path)?,
        FileAction::Export(path) => {
            export_destination(path)?;
            state.export(path)?;
        }
        FileAction::Restore => state.restore()?,
        FileAction::Reset => state.reset()?,
    }
    Ok(state.active().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::{parse_cli, CliCommand};

    #[test]
    fn exact_theme_commands_accept_unicode_paths_and_reject_extra_modes() {
        for action in ["--theme-import", "--theme-export"] {
            let path = "D:\\a b\\蓝青.json";
            let cmd = parse_cli(&[action.into(), path.into()]).unwrap();
            assert_eq!(
                cmd,
                CliCommand::Theme(if action.ends_with("import") {
                    FileAction::Import(path.into())
                } else {
                    FileAction::Export(path.into())
                })
            );
            for wrong in ["", "--restore", "--try", "--quit", "--diagnose"] {
                assert!(parse_cli(&[action.into(), wrong.into()]).is_err());
            }
            assert!(parse_cli(&[action.into()]).is_err());
        }
        assert_eq!(
            parse_cli(&["--theme-restore".into()]),
            Ok(CliCommand::Theme(FileAction::Restore))
        );
        assert_eq!(
            parse_cli(&["--theme-reset".into()]),
            Ok(CliCommand::Theme(FileAction::Reset))
        );
        assert!(parse_cli(&["--theme-reset".into(), "--try".into()]).is_err());
        for reserved in [
            "BOARD.JSON",
            "theme-state.json",
            "display_views.json",
            "x:tag.json",
            "NUL.json",
            "CON.theme.json",
            "lpt1.JSON",
            "stream:tag.json",
            "not-an-export.exe",
        ] {
            assert!(export_destination(Path::new(reserved)).is_err());
        }
        assert!(export_destination(Path::new("用户.theme.JSON")).is_ok());
    }
}
