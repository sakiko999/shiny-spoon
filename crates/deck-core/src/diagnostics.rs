//! Read-only profile checks. Report only fixed status codes, counts and
//! versions. Parse errors, names, launch parameters and paths stay local.
use crate::shell::{ShellJournal, STATE_FILE_NAME};
use crate::store::{backups, decode_board, layout_version, read_optional, unsaved_count};
use crate::BOARD_VERSION;
use serde::Serialize;
use std::{io, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Document {
    Missing,
    Valid,
    Legacy,
    Newer,
    Invalid,
    Unreadable,
}

impl Document {
    fn inspect(path: &Path) -> Self {
        let bytes = match read_optional(path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Self::Missing,
            Err(_) => return Self::Unreadable,
        };
        let version = layout_version(&bytes);
        if version.is_some_and(|v| v > u64::from(BOARD_VERSION)) {
            Self::Newer
        } else if decode_board(&bytes).is_err() {
            Self::Invalid
        } else if version.is_some_and(|v| v < u64::from(BOARD_VERSION)) {
            Self::Legacy
        } else {
            Self::Valid
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LayoutAction {
    None,
    FirstRun,
    MigrateOnStart,
    UpgradeRequired,
    RecoverLayout,
    InspectManually,
}

#[derive(Debug, Serialize)]
struct LayoutCheck {
    primary: Document,
    backups: [Document; 3],
    unsaved: Option<usize>,
    action: LayoutAction,
    recover_from: Option<usize>,
}

impl LayoutCheck {
    fn inspect(root: &Path) -> Self {
        let path = root.join("board.json");
        let primary = Document::inspect(&path);
        let backups = backups(&path).map(|p| Document::inspect(&p));
        let unsaved = unsaved_count(&path, None).ok();
        // The recovery command skips malformed snapshots, but stops on I/O
        // errors. Avoid recommending a backup it would not reach.
        let recover_from = if matches!(primary, Document::Missing | Document::Invalid) {
            backups
                .iter()
                .take_while(|&&b| b != Document::Unreadable)
                .position(|state| matches!(state, Document::Valid | Document::Legacy))
                .map(|i| i + 1)
        } else {
            None
        };
        let action = match primary {
            Document::Valid => LayoutAction::None,
            Document::Legacy => LayoutAction::MigrateOnStart,
            Document::Newer => LayoutAction::UpgradeRequired,
            Document::Missing if backups == [Document::Missing; 3] && unsaved == Some(0) => {
                LayoutAction::FirstRun
            }
            _ if recover_from.is_some() => LayoutAction::RecoverLayout,
            _ => LayoutAction::InspectManually,
        };
        Self {
            primary,
            backups,
            unsaved,
            action,
            recover_from,
        }
    }

    fn ok(&self) -> bool {
        matches!(
            self.action,
            LayoutAction::None | LayoutAction::FirstRun | LayoutAction::MigrateOnStart
        ) && self.unsaved == Some(0)
            && self
                .backups
                .iter()
                .all(|b| matches!(b, Document::Missing | Document::Valid | Document::Legacy))
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ShellState {
    Clear,
    InUse,
    PendingRestore,
    Invalid,
    Unreadable,
}

#[derive(Debug, Serialize)]
pub struct ProfileReport {
    schema: u32,
    version: &'static str,
    instance_running: bool,
    layout: LayoutCheck,
    shell: ShellState,
    ok: bool,
}

impl ProfileReport {
    pub fn inspect(root: &Path, instance_running: bool) -> Self {
        let layout = LayoutCheck::inspect(root);
        let shell = match ShellJournal::read(&root.join(STATE_FILE_NAME)) {
            Ok(None) => ShellState::Clear,
            Ok(Some(_)) if instance_running => ShellState::InUse,
            Ok(Some(_)) => ShellState::PendingRestore,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => ShellState::Invalid,
            Err(_) => ShellState::Unreadable,
        };
        let ok = !instance_running && layout.ok() && shell == ShellState::Clear;
        Self {
            schema: 1,
            version: env!("CARGO_PKG_VERSION"),
            instance_running,
            layout,
            shell,
            ok,
        }
    }

    pub fn ok(&self) -> bool {
        self.ok
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("profile report contains only simple scalar values")
    }
}
