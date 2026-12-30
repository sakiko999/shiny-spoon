//! A local, modal view of validated card data. The only navigation targets are
//! positions on this board and text for its existing search field.
use super::App;
use crate::scene::{CardHit, CardLayout, CardView};
use crate::tray::{CMD_CARDS_EXPORT, CMD_CARDS_INSTALL, CMD_CARDS_REMOVE, CMD_CARDS_SHOW};
use crate::window::{MouseBtn, WinEvent};
use crate::{configuration, win_util};
use deck_core::cards::{CardFile, CardPack, Content};
use std::io;
use windows::core::{w, HSTRING};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL,
};

fn notice(host: isize, text: &str, confirm: bool) -> bool {
    let flags = if confirm {
        MB_OKCANCEL | MB_DEFBUTTON2
    } else {
        MB_OK
    };
    unsafe {
        MessageBoxW(
            Some(win_util::hwnd(host)),
            &HSTRING::from(text),
            w!("SmoothDeck • Cards"),
            flags | MB_ICONINFORMATION,
        ) == IDOK
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Hit(CardHit),
    Card(usize),
    Item(usize),
    Ignore,
}

fn navigation(view: CardView, count: usize, content: &Content, event: &WinEvent) -> Action {
    use Action::*;
    use CardHit::*;
    let tasks = content.tasks().len();
    let next_item = || Item((view.item + 1).min(tasks.saturating_sub(1)));
    let prev_item = || Item(view.item.saturating_sub(1));
    match event {
        WinEvent::KeyDown(0x1b | 0x75) => Hit(Close),
        WinEvent::KeyDown(0x70) => Hit(Details),
        WinEvent::KeyDown(0x25 | 0x21) => Hit(Previous),
        WinEvent::KeyDown(0x27 | 0x22) => Hit(Next),
        WinEvent::KeyDown(0x24) => Card(0),
        WinEvent::KeyDown(0x23) => Card(count.saturating_sub(1)),
        WinEvent::KeyDown(0x26) if tasks > 0 => prev_item(),
        WinEvent::KeyDown(0x28) if tasks > 0 => next_item(),
        WinEvent::KeyDown(0x0d | 0x20) if tasks > 0 => Hit(Check(view.item)),
        WinEvent::KeyDown(0x0d)
            if matches!(content, Content::Page { .. } | Content::Search { .. }) =>
        {
            Hit(Open)
        }
        WinEvent::Wheel(delta, false) if tasks > 0 && *delta > 0 => prev_item(),
        WinEvent::Wheel(delta, false) if tasks > 0 && *delta < 0 => next_item(),
        WinEvent::Wheel(delta, horiz) if *delta != 0 => Hit(if (*delta > 0) == *horiz {
            Next
        } else {
            Previous
        }),
        _ => Ignore,
    }
}

fn details(file: &CardFile, view: CardView, content: &Content) -> String {
    match content {
        Content::Note { text } => text.clone(),
        Content::Progress { value, label } => format!("{label}    {value}%"),
        Content::Page { number } => format!("Page {number}"),
        Content::Search { query } => format!("Local search\n{query}"),
        Content::Checklist { items } => items
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mark = if file.checked(view.index, i) {
                    "✓"
                } else {
                    "○"
                };
                format!("{mark}    {s}")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

impl App {
    fn show_cards(&mut self) {
        if !self.can_show_panel() || self.overview.is_some() || self.search_focused {
            notice(
                self.host,
                "Close other tools and finish editing before opening Cards.",
                false,
            );
            return;
        }
        if self.cards.as_ref().and_then(CardFile::pack).is_none() {
            let tip = if self.cards.is_none() {
                "Your cards file could not be read. It has been preserved. Exit SmoothDeck and check cards-state.json."
            } else {
                "Choose Cards → Install cards in the tray to add a local JSON pack."
            };
            notice(self.host, tip, false);
            return;
        }
        self.reveal_desktop_for_tool();
        self.scene.set_hover(None, self.motion());
        self.card_view = Some(CardView::default());
        self.dirty = true;
    }

    pub(super) fn cards_command(&mut self, cmd: usize) {
        if cmd == CMD_CARDS_SHOW {
            self.show_cards();
            return;
        }
        if let Err(e) = self.edit_cards(cmd) {
            crate::report_error(&format!("Cards operation failed. {e}"));
        }
    }
    fn edit_cards(&mut self, cmd: usize) -> io::Result<()> {
        let file = self.cards.as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Preserving unreadable cards-state.json. Check it after exiting SmoothDeck.",
            )
        })?;
        match cmd {
            CMD_CARDS_INSTALL => {
                let Some(path) = win_util::open_file_dialog(
                    self.host,
                    "Install local cards",
                    &[("Card packs", "*.json")],
                ) else {
                    return Ok(());
                };
                let pack = CardPack::open(&path)?;
                let prompt=format!("Install {} ({} cards)?\n\nReplaces the current pack. Only matching checklist items keep their checkmarks.",pack.name(),pack.cards().len());
                if notice(self.host, &prompt, true) {
                    file.install_pack(pack)?;
                    if self.can_show_panel() && !self.search_focused {
                        self.show_cards();
                    }
                }
            }
            CMD_CARDS_EXPORT => {
                let Some(path) = win_util::save_json_dialog(
                    self.host,
                    "Export to a new file without checkmarks",
                    "SmoothDeck.cards.json",
                ) else {
                    return Ok(());
                };
                configuration::export_destination(&path)?;
                file.export(&path)?;
                notice(
                    self.host,
                    "Export includes all card text and icons. Review before sharing.",
                    false,
                );
            }
            CMD_CARDS_REMOVE => {
                if file.pack().is_some()
                    && notice(
                        self.host,
                        "Remove these cards and all saved checkmarks? This cannot be undone.",
                        true,
                    )
                {
                    file.remove()?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn route_cards(&mut self, event: &WinEvent) -> bool {
        use Action::*;
        use CardHit::*;
        let Some(mut view) = self.card_view else {
            if matches!(event, WinEvent::KeyDown(0x75))
                && self.overview.is_none()
                && !self.search_focused
                && self.can_show_panel()
            {
                self.show_cards();
                return true;
            }
            return false;
        };
        if super::input::dismiss_panel(event) {
            self.card_view = None;
            self.dirty = true;
            return false;
        }
        let Some(file) = self.cards.as_mut() else {
            self.card_view = None;
            self.dirty = true;
            return true;
        };
        let Some(pack) = file.pack() else {
            self.card_view = None;
            self.dirty = true;
            return true;
        };
        let count = pack.cards().len();
        let card = &pack.cards()[view.index];
        let content = card.content();
        let grid = CardLayout::for_content(&self.scene.layout, view, count, content);
        let hit =
            |x: i32, y: i32| grid.hit(x as f32 / self.scene.scale, y as f32 / self.scene.scale);
        let action = match event {
            WinEvent::Press(MouseBtn::Left, x, y) => {
                view.press = hit(*x, *y);
                self.card_view = Some(view);
                return true;
            }
            WinEvent::Release(MouseBtn::Left, x, y) => {
                let target = view.press.take().filter(|t| Some(*t) == hit(*x, *y));
                self.card_view = Some(view);
                target.map_or(Ignore, Hit)
            }
            WinEvent::Press(..) => Hit(Close),
            WinEvent::Move(..) | WinEvent::Leave | WinEvent::Release(..) => return true,
            WinEvent::KeyDown(_) | WinEvent::Char(_) | WinEvent::Wheel(..) => {
                navigation(view, count, content, event)
            }
            _ => return false,
        };
        let next = match action {
            Hit(Next) => Card((view.index + 1).min(count - 1)),
            Hit(Previous) => Card(view.index.saturating_sub(1)),
            Hit(Above | Below) => Item(grid.adjacent(action == Hit(Below))),
            _ => action,
        };
        view.press = None;
        match next {
            Hit(Close) => self.card_view = None,
            Hit(Details) => {
                let text = details(file, view, content);
                notice(
                    self.host,
                    &format!("{}    •    {}\n\n{text}", pack.name(), card.title()),
                    false,
                );
                self.card_view = Some(view);
            }
            Hit(Check(i)) => {
                view.item = i;
                if let Err(error) = file.toggle(view.index, i) {
                    crate::report_error(&format!("Could not save checkmark. {error}"));
                }
                self.card_view = Some(view);
            }
            Hit(Open) => match content {
                Content::Page { number } => {
                    let page = usize::from(*number) - 1;
                    if page < self.board.pages.len() {
                        self.card_view = None;
                        self.current_page = page;
                        self.focus_first_tile();
                    } else {
                        notice(self.host, "This page is not on your desktop.", false);
                    }
                }
                Content::Search { query } => {
                    self.card_view = None;
                    self.search_query = query.clone();
                    self.search_focused = true;
                    self.clear_navigation();
                    self.update_search();
                }
                _ => {}
            },
            Item(item) => {
                view.item = item.min(content.tasks().len().saturating_sub(1));
                self.card_view = Some(view);
            }
            Card(index) => {
                if index != view.index {
                    view = CardView {
                        index,
                        ..Default::default()
                    };
                }
                self.card_view = Some(view);
            }
            _ => return true,
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use CardHit::*;
    #[test]
    fn only_an_explicit_return_opens_a_target_and_characters_cannot_activate_twice() {
        let view = CardView::default();
        let search = Content::Search {
            query: "Docs".into(),
        };
        let tasks = Content::Checklist {
            items: vec!["One".into(), "Two".into()],
        };
        assert_eq!(
            navigation(view, 2, &search, &WinEvent::KeyDown(13)),
            Hit(Open)
        );
        assert_eq!(navigation(view, 2, &search, &WinEvent::KeyDown(32)), Ignore);
        assert_eq!(
            navigation(view, 2, &tasks, &WinEvent::KeyDown(32)),
            Hit(Check(0))
        );
        for content in [&search, &tasks] {
            for ch in [' ', '\r', 'a', '1'] {
                assert_eq!(navigation(view, 2, content, &WinEvent::Char(ch)), Ignore);
            }
            assert_eq!(
                navigation(view, 2, content, &WinEvent::KeyDown(0x1b)),
                Hit(Close)
            );
            assert_eq!(
                navigation(view, 2, content, &WinEvent::KeyDown(0x23)),
                Card(1)
            );
        }
        assert_eq!(
            navigation(view, 2, &tasks, &WinEvent::Wheel(-120, false)),
            Item(1)
        );
        assert_eq!(
            navigation(view, 2, &tasks, &WinEvent::Wheel(-120, true)),
            Hit(Previous)
        );
        assert_eq!(
            navigation(view, 2, &search, &WinEvent::Wheel(-120, false)),
            Hit(Next)
        );
        assert_eq!(
            navigation(
                view,
                2,
                &Content::Note {
                    text: "Note".into()
                },
                &WinEvent::KeyDown(13)
            ),
            Ignore
        );
    }
}
