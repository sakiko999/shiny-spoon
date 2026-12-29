//! Compact page controls. Use the same rectangles for painting and pointer input.
use super::{Align, HitAction, HitZone, Painter, Palette, TextStyle};
use deck_core::layout::ItemPage;
use smooth_shapes::{rect, Rect};

#[derive(Clone, Copy)]
pub(super) struct Pager {
    pub previous: Rect,
    pub counter: Rect,
    pub next: Rect,
}

impl Pager {
    pub fn at_right(row: Rect, pages: usize) -> Self {
        let size = row.h.min(42.0);
        let gap = 4.0;
        let counter_w = (pages.max(1).ilog10() as f32 * 18.0 + 48.0).min(110.0);
        let y = row.cy() - size * 0.5;
        let next = rect(row.right() - size, y, size, size);
        let counter = rect(next.x - gap - counter_w, y, counter_w, size);
        let previous = rect(counter.x - gap - size, y, size, size);
        Self {
            previous,
            counter,
            next,
        }
    }

    pub fn centered(row: Rect, pages: usize) -> Self {
        let mut controls = Self::at_right(row, pages);
        let shift = row.cx() - controls.counter.cx();
        controls.previous.x += shift;
        controls.counter.x += shift;
        controls.next.x += shift;
        controls
    }

    pub fn add_hits(&self, hits: &mut Vec<HitZone>, page: &ItemPage, step: fn(isize) -> HitAction) {
        for (rect, delta) in [(self.previous, -1), (self.next, 1)] {
            if page.step(delta) != page.index {
                hits.push(HitZone {
                    rect,
                    action: step(delta),
                });
            }
        }
    }

    pub fn paint(&self, p: &mut Painter, origin: Rect, page: &ItemPage, pal: &Palette) {
        let local = |r: Rect| rect(r.x - origin.x, r.y - origin.y, r.w, r.h);
        for (button, delta, label) in [(self.previous, -1, "‹"), (self.next, 1, "›")] {
            let enabled = page.step(delta) != page.index;
            let bounds = local(button);
            if enabled {
                p.fill(bounds.inset(2., 2.), bounds.h * 0.5, pal.well);
            }
            p.text(
                label,
                bounds,
                TextStyle {
                    size: bounds.h * 0.70,
                    weight: 600,
                    align: Align::Center,
                    color: if enabled {
                        pal.text
                    } else {
                        pal.text.alpha(0.35)
                    },
                    wrap: false,
                },
            );
        }
        p.text(
            &format!("{} / {}", page.index + 1, page.count),
            local(self.counter),
            TextStyle {
                size: (origin.h * 0.38).clamp(14.0, 18.0),
                weight: 600,
                align: Align::Center,
                color: pal.text,
                wrap: false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::layout::ScreenLayout;

    #[test]
    fn arrows_fit_header_and_only_enable_reachable_directions() {
        let layout = ScreenLayout::compute(640., 460., 8, 4, 56., 0, 1);
        let header = layout.folder_title_rect(layout.folder_modal_rect(500));
        let first = layout.folder_page(500, 0);
        let controls = Pager::at_right(header, first.count);
        assert!(controls.previous.x >= header.x + 100.);
        assert!(controls.previous.right() <= controls.counter.x);
        assert!(controls.counter.right() <= controls.next.x);
        assert!(controls.next.right() <= header.right());
        for (p, directions) in [(0, vec![1]), (1, vec![-1, 1]), (usize::MAX, vec![-1])] {
            let mut hits = Vec::new();
            let page = layout.folder_page(500, p);
            controls.add_hits(&mut hits, &page, HitAction::StepFolder);
            assert_eq!(hits.len(), directions.len());
            for (hit, direction) in hits.iter().zip(directions) {
                assert_eq!(hit.action, HitAction::StepFolder(direction));
            }
        }
    }

    #[test]
    fn search_controls_are_centered_and_only_hit_enabled_arrows() {
        let layout = ScreenLayout::compute(640., 460., 8, 4, 56., 0, 1);
        let row = layout.search_footer_rect();
        for selected in [0, 12, 23] {
            let page = layout.search_page(24, selected);
            let controls = Pager::centered(row, page.count);
            let mut hits = Vec::new();
            controls.add_hits(&mut hits, &page, HitAction::StepSearch);
            assert!((controls.counter.cx() - row.cx()).abs() < 0.001);
            assert!(controls.previous.x >= row.x && controls.next.right() <= row.right());
            assert_eq!(
                hits.iter().any(|z| z.action == HitAction::StepSearch(-1)),
                selected != 0
            );
            assert_eq!(
                hits.iter().any(|z| z.action == HitAction::StepSearch(1)),
                selected != 23
            );
        }
    }

    #[test]
    fn deleting_the_last_item_or_resizing_never_strands_an_empty_page() {
        let full = ScreenLayout::compute(1920., 1080., 8, 4, 56., 0, 1);
        let small = ScreenLayout::compute(640., 460., 8, 4, 56., 0, 1);
        let last = full.folder_page(21, 1);
        assert_eq!(last.items, 20..21);
        let after = full.folder_page(20, last.index);
        assert_eq!(after.items, 0..20);
        // 21 results can fit on two pages on both displays. Use enough
        // items to force a page-count difference on resize.
        let compact = small.folder_page(101, usize::MAX);
        let expanded = full.folder_page(101, usize::MAX);
        assert!(compact.index > expanded.index);
        let restored = full.folder_page(101, compact.index);
        assert_eq!(restored, expanded);
        assert_eq!(restored.items, 100..101);
        assert_eq!(full.folder_page(0, last.index).items, 0..0);
    }
}
