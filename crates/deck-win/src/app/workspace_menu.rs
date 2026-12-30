//! Only an explicit confirmation may turn a tray preview into window moves.
use crate::tray::{
    CMD_WORKSPACE_CAPTURE, CMD_WORKSPACE_KEEP, CMD_WORKSPACE_PREVIEW, CMD_WORKSPACE_RESTORE,
};
use crate::{win_util, workspaces};
use deck_core::workspace::{Item, Outcome, Report, Workspace};
use std::io;
use windows::core::{w, HSTRING};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL,
};

fn describe(item: &Item) -> String {
    let detail = match item.outcome {
        Outcome::Planned => item
            .target
            .map(|r| format!("{} × {} at ({}, {})", r.width(), r.height(), r.0, r.1))
            .unwrap_or_default(),
        Outcome::Unchanged => "Already in position".into(),
        Outcome::Missing => "Not running".into(),
        Outcome::Ambiguous => "Multiple matches, skipped".into(),
        Outcome::Protected => "Window unavailable, skipped".into(),
        Outcome::TooSmall => "Insufficient room".into(),
        Outcome::Changed => "Position changed, skipped".into(),
        Outcome::Moved => "Moved".into(),
        Outcome::Closed => "Closed".into(),
        Outcome::Failed => "Could not move".into(),
        Outcome::Restored => "Restored".into(),
        Outcome::Deferred => "Pending".into(),
    };
    let fallback = if item.fallback && item.target.is_some() {
        " (using primary display)"
    } else {
        ""
    };
    format!("{}    {detail}{fallback}", item.process)
}

fn summary(report: &Report) -> String {
    let moved = report
        .items
        .iter()
        .filter(|i| i.outcome == Outcome::Moved)
        .count();
    let restored = report
        .items
        .iter()
        .chain(&report.rollback)
        .filter(|i| i.outcome == Outcome::Restored)
        .count();
    let skipped = report
        .items
        .iter()
        .filter(|i| {
            !matches!(
                i.outcome,
                Outcome::Moved | Outcome::Restored | Outcome::Failed
            )
        })
        .count();
    let status = if !report.success && report.pending > 0 {
        "Some windows could not be restored. Choose Restore positions again when they are available."
    } else if !report.success {
        "Apply interrupted. Checked previous positions and left later edits alone."
    } else if report.pending > 0 {
        "Choose Restore positions to undo, or Keep positions before switching again."
    } else {
        "No pending workspace changes."
    };
    format!(
        "{}\n\nMoved {moved}   •   Restored {restored}   •   Skipped {skipped}\n\n{status}",
        report.name
    )
}

fn message(owner: isize, text: &str, confirm: bool) -> bool {
    let buttons = if confirm {
        MB_OKCANCEL | MB_DEFBUTTON2
    } else {
        MB_OK
    };
    unsafe {
        MessageBoxW(
            Some(win_util::hwnd(owner)),
            &HSTRING::from(text),
            w!("SmoothDeck • Workspaces"),
            buttons | MB_ICONINFORMATION,
        ) == IDOK
    }
}

fn confirm(owner: isize, report: &Report) -> bool {
    let changes = report
        .items
        .iter()
        .filter(|i| i.outcome == Outcome::Planned)
        .count();
    let pages = report.items.chunks(7);
    let count = pages.len();
    for (index, group) in pages.enumerate() {
        let rows = group.iter().map(describe).collect::<Vec<_>>().join("\n");
        let action = if index + 1 < count {
            "Continue preview".into()
        } else if changes > 0 {
            format!("Move {changes} window(s) now? You can restore their positions from the tray.")
        } else {
            "No windows need to move.".into()
        };
        let prompt = format!(
            "{}    •    {} / {count}\n\n{rows}\n\n{action}",
            report.name,
            index + 1
        );
        if !message(owner, &prompt, index + 1 < count || changes > 0) {
            return false;
        }
    }
    changes > 0
}

fn handle(owner: isize, cmd: usize) -> io::Result<()> {
    let report=match cmd {
        CMD_WORKSPACE_CAPTURE=>{
            let Some(path)=win_util::save_json_dialog(owner,"Capture a new workspace","Desktop.workspace.json")else{return Ok(())};
            workspaces::capture(&path)?;
            message(owner,"Saved eligible, unambiguous application positions. The file contains process names and display keys. Review it before sharing.",false);
            return Ok(());
        }
        CMD_WORKSPACE_PREVIEW=>{
            let Some(path)=win_util::open_file_dialog(owner,"Preview workspace",&[("Workspaces","*.json")])else{return Ok(())};
            let layout=Workspace::open(&path)?;
            let preview=workspaces::preview(&layout)?;
            if !confirm(owner,&preview){return Ok(());}
            workspaces::apply(&layout,Some(&preview))?
        }
        CMD_WORKSPACE_RESTORE if message(owner,"Restore the last workspace positions? Windows you moved afterwards will be left in place.",true)=>workspaces::restore()?,
        CMD_WORKSPACE_KEEP if message(owner,"Keep these window positions and discard the pending workspace undo record?",true)=>workspaces::keep()?,
        _=>return Ok(()),
    };
    message(owner, &summary(&report), false);
    Ok(())
}

impl super::App {
    pub(super) fn workspace_action(&mut self, cmd: usize) {
        if self.session_locked {
            return;
        }
        self.cancel_drag();
        self.close_taskbar_popovers();
        if let Err(error) = handle(self.host, cmd) {
            crate::report_error(&format!("Workspace operation failed. {error}"));
        }
        self.refresh_windows();
        self.taskbar_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::workspace::{Bounds, Operation};

    #[test]
    fn preview_labels_fallback_and_pending_undo_are_explicit() {
        let mut item = Item {
            process: "Editor.exe".into(),
            id: Some("window-1111111111111111".into()),
            display: "display-1111111111111111".into(),
            fallback: true,
            before: Some(Bounds(-500, 20, -100, 400)),
            target: Some(Bounds(0, 20, 1024, 768)),
            observed: None,
            outcome: Outcome::Planned,
        };
        let caption = describe(&item);
        assert!(caption.contains("1024 × 748 at (0, 20)") && caption.contains("primary display"));
        assert!(!caption.contains("window-"));
        item.outcome = Outcome::Deferred;
        let report = Report {
            version: 1,
            name: "Writing".into(),
            operation: Operation::Restore,
            items: vec![item],
            rollback: vec![],
            pending: 1,
            success: false,
        };
        assert!(summary(&report).contains("Restore positions again"));
    }
}
