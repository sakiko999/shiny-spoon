use super::{rect, Align, Rect, Scene, ScreenLayout, TextStyle, Vector3};
use deck_core::cards::{CardFile, Content};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CardHit {
    Close,
    Previous,
    Next,
    Above,
    Below,
    Details,
    Check(usize),
    Open,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CardView {
    pub index: usize,
    pub item: usize,
    pub press: Option<CardHit>,
}

pub(crate) struct CardLayout {
    panel: Rect,
    title: Rect,
    body: Rect,
    page: Rect,
    buttons: Vec<(CardHit, Rect)>,
}

impl CardLayout {
    fn new(l: &ScreenLayout, view: CardView, count: usize, tasks: usize, action: bool) -> Self {
        use CardHit::*;
        let available = l.screen_h - l.bottom_inset;
        let text = l.typo.bar_text_size;
        let width = (l.screen_w - 32.).min(680. + (text - 13.5) * 24.);
        let row = (text * 2.7 + 14.).ceil();
        let height = (available - 24.).min(190. + (row * (tasks as f32)).max(200.));
        let panel = rect(
            (l.screen_w - width) * 0.5,
            (available - height) * 0.5,
            width,
            height,
        );
        let header = rect(20., 8., width - 40., 40.);
        let mut buttons = vec![
            (Close, rect(width - 56., 8., 40., 40.)),
            (Details, rect(width - 102., 8., 40., 40.)),
        ];
        let title = rect(22., 50., width - 44., 56.);
        let page = rect(20., height - 50., width - 40., 40.);
        if view.index > 0 {
            buttons.push((Previous, rect(page.x, page.y, 48., 40.)));
        }
        if view.index + 1 < count {
            buttons.push((Next, rect(page.right() - 48., page.y, 48., 40.)));
        }
        let body = rect(
            header.x,
            title.bottom() + 6.,
            width - 40.,
            page.y - title.bottom() - 14.,
        );
        if tasks > 0 {
            let rows = ((body.h / row).floor() as usize).max(1).min(tasks);
            let first = (view.item / rows) * rows;
            let w = if rows < tasks { body.w - 50. } else { body.w };
            for i in first..(first + rows).min(tasks) {
                buttons.push((
                    Check(i),
                    rect(body.x, body.y + (i - first) as f32 * row, w, row - 4.),
                ));
            }
            if first > 0 {
                buttons.push((Above, rect(body.right() - 40., body.y, 40., 40.)));
            }
            if first + rows < tasks {
                buttons.push((
                    Below,
                    rect(body.right() - 40., body.bottom() - 40., 40., 40.),
                ));
            }
        } else if action {
            buttons.push((Open, body.inset(12., (body.h - 84.).max(0.) * 0.5)));
        }
        Self {
            panel,
            title,
            body,
            page,
            buttons,
        }
    }

    pub fn for_content(l: &ScreenLayout, view: CardView, count: usize, content: &Content) -> Self {
        Self::new(
            l,
            view,
            count,
            content.tasks().len(),
            matches!(content, Content::Search { .. } | Content::Page { .. }),
        )
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<CardHit> {
        if !self.panel.contains(x, y) {
            return Some(CardHit::Close);
        }
        self.buttons
            .iter()
            .find(|(_, r)| r.contains(x - self.panel.x, y - self.panel.y))
            .map(|(h, _)| *h)
    }
    pub fn adjacent(&self, down: bool) -> usize {
        let mut checks = self.buttons.iter().filter_map(|(t, _)| {
            if let CardHit::Check(i) = t {
                Some(*i)
            } else {
                None
            }
        });
        if down {
            checks.next_back().unwrap_or_default() + 1
        } else {
            checks.next().unwrap_or_default().saturating_sub(1)
        }
    }
}

impl Scene {
    pub fn set_cards(&mut self, file: &CardFile, view: CardView) -> bool {
        use CardHit::*;
        let Some(pack) = file.pack() else {
            return false;
        };
        let Some(card) = pack.cards().get(view.index) else {
            return false;
        };
        let grid = CardLayout::for_content(&self.layout, view, pack.cards().len(), card.content());
        let panel = grid.panel;
        let k = self.scale;
        let _ = self.overview.visual.SetOffset(Vector3 {
            X: panel.x * k,
            Y: panel.y * k,
            Z: 0.,
        });
        let pal = &self.pal;
        let typo = &self.layout.typo;
        let body = grid.body;
        let size = typo.bar_text_size;
        let text = TextStyle {
            size,
            weight: 500,
            color: pal.text,
            align: Align::Left,
            wrap: true,
        };
        let centered = TextStyle {
            align: Align::Center,
            ..text
        };
        let page = format!("{}   /   {}", view.index + 1, pack.cards().len());
        let painted = self
            .overview
            .paint(panel.w, panel.h, k, |p| {
                p.fill(p.area(), 22., pal.solid);
                p.stroke(p.area().inset(1., 1.), 22., 2., pal.line);
                p.text(
                    pack.name(),
                    rect(24., 8., panel.w - 144., 40.),
                    TextStyle {
                        size: typo.bar_btn_text_size,
                        weight: 600,
                        color: pal.dim,
                        wrap: false,
                        ..text
                    },
                );
                let mut title = grid.title;
                if let Some(rows) = card.pixels() {
                    let step = (42. * k / rows.len() as f32).floor().max(1.) / k;
                    let edge = step * rows.len() as f32;
                    let ox = title.x + (46. - edge) * 0.5;
                    let oy = title.y + (title.h - edge) * 0.5;
                    for (y, row) in rows.iter().enumerate() {
                        let mut start = None;
                        for (x, b) in row.bytes().chain([b'.']).enumerate() {
                            if b == b'#' {
                                start.get_or_insert(x);
                            } else if let Some(i) = start.take() {
                                p.fill(
                                    rect(
                                        ox + i as f32 * step,
                                        oy + y as f32 * step,
                                        (x - i) as f32 * step,
                                        step,
                                    ),
                                    0.,
                                    pal.accent,
                                );
                            }
                        }
                    }
                    title.x += 60.;
                    title.w -= 60.;
                }
                p.text(
                    card.title(),
                    title,
                    TextStyle {
                        size: typo.drawer_title_size,
                        weight: 650,
                        wrap: false,
                        ..text
                    },
                );
                let message = match card.content() {
                    Content::Search { query } => format!("Search    ·    {query}"),
                    Content::Page { number } => format!("Go to page {number}"),
                    Content::Progress { label, value } => {
                        let bar =
                            rect(body.x + 20., body.y + body.h * 0.5 + 24., body.w - 40., 12.);
                        p.text(
                            &format!("{label}    {value}%"),
                            rect(body.x, body.y, body.w, bar.y - body.y - 8.),
                            centered,
                        );
                        p.fill(bar, 6., pal.track);
                        if *value > 0 {
                            p.fill(
                                rect(bar.x, bar.y, bar.w * f32::from(*value) / 100., bar.h),
                                6.,
                                pal.accent,
                            );
                        }
                        String::new()
                    }
                    Content::Note { text: note } => {
                        p.fill(body, 14., pal.well);
                        p.text(note, body.inset(16., 8.), text);
                        String::new()
                    }
                    Content::Checklist { .. } => String::new(),
                };
                for &(button, r) in &grid.buttons {
                    match button {
                        Check(i) => {
                            let checked = file.checked(view.index, i);
                            p.fill(r, 12., if i == view.item { pal.track } else { pal.well });
                            if i == view.item {
                                p.stroke(r.inset(1., 1.), 12., 2., pal.accent);
                            }
                            let check = rect(r.x + 14., r.y + r.h * 0.5 - 11., 22., 22.);
                            if checked {
                                p.fill(check, 5., pal.accent);
                                p.icon('\u{e73e}', check, 15., pal.on_accent);
                            } else {
                                p.stroke(check, 5., 1.5, pal.text);
                            }
                            p.text(
                                &card.content().tasks()[i],
                                rect(r.x + 50., r.y, r.w - 64., r.h),
                                text,
                            );
                        }
                        Open => {
                            p.fill(r, 14., pal.accent);
                            p.text(
                                &message,
                                r.inset(10., 4.),
                                TextStyle {
                                    color: pal.on_accent,
                                    weight: 600,
                                    ..centered
                                },
                            );
                        }
                        other => {
                            let icon = match other {
                                Previous => '\u{e76b}',
                                Next => '\u{e76c}',
                                Details => '\u{e946}',
                                Above => '\u{e70e}',
                                Below => '\u{e70d}',
                                _ => '\u{e711}',
                            };
                            p.fill(r, 11., pal.track);
                            p.icon(icon, r, 17., pal.text);
                        }
                    }
                }
                let hint = if panel.w >= 670. && typo.bar_btn_text_size <= 16. {
                    format!("←  {page}  →      ·      F1  Details      ·      Esc  Close")
                } else {
                    page
                };
                p.text(
                    &hint,
                    grid.page.inset(58., 0.),
                    TextStyle {
                        size: typo.bar_btn_text_size,
                        wrap: false,
                        ..centered
                    },
                );
            })
            .is_ok();
        let shown = self.overview.visual.SetIsVisible(painted).is_ok();
        painted && shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::layout::ScreenLayoutOptions;

    #[test]
    fn active_check_is_in_bounds_and_each_button_has_a_unique_hit_target() {
        for (w, h, bottom) in [(640., 460., 150.), (960., 540., 76.), (2560., 1440., 60.)] {
            for text_scale in [1., 1.5, 2.25] {
                let l = ScreenLayout::compute_with_options(
                    w,
                    h,
                    ScreenLayoutOptions {
                        text_scale,
                        bottom_inset: bottom,
                        ..Default::default()
                    },
                );
                for index in 0..12 {
                    for item in 0..8 {
                        let view = CardView {
                            index,
                            item,
                            press: None,
                        };
                        let grid = CardLayout::new(&l, view, 12, 8, false);
                        let panel = grid.panel;
                        assert!(panel.bottom() <= h - l.bottom_inset);
                        assert!(grid
                            .buttons
                            .iter()
                            .any(|(target, _)| *target == CardHit::Check(item)));
                        assert_eq!(grid.hit(0., 0.), Some(CardHit::Close));
                        for (target, r) in &grid.buttons {
                            assert!(
                                r.x >= 0.
                                    && r.y >= 0.
                                    && r.right() <= panel.w
                                    && r.bottom() <= panel.h
                            );
                            assert!(r.w >= 32. && r.h >= 32.);
                            assert_eq!(
                                grid.hit(panel.x + r.x + r.w * 0.5, panel.y + r.y + r.h * 0.5),
                                Some(*target)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn informational_cards_have_no_action_target() {
        let l = ScreenLayout::compute(960., 540., 6, 4, 64., 0, 1);
        for action in [false, true] {
            let grid = CardLayout::new(&l, CardView::default(), 1, 0, action);
            assert_eq!(
                grid.buttons.iter().any(|(k, _)| *k == CardHit::Open),
                action
            );
            assert!(!grid
                .buttons
                .iter()
                .any(|(k, _)| matches!(k, CardHit::Next | CardHit::Previous)));
        }
    }
}
