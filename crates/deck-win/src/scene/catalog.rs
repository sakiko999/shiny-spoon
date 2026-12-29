//! Add & Organize drawer. The same logical rows drive icon caching, drawing
//! and absolute hit testing, even on a display that fits only two rows of tools.
use super::{
    paint_slot_icon_only, Align, AppItem, HitAction, HitZone, IconStore, Pager, Painter, Palette,
    ScreenLayout, TextStyle,
};
use deck_core::{layout::CatalogPage, rect, Rect, Slot};

fn tools() -> [(&'static str, HitAction); 4] {
    [
        ("+ New Folder", HitAction::NewFolderCard),
        ("Smart Group", HitAction::SmartGroupFolders),
        ("+ Exe / File", HitAction::AddCustomFile),
        ("+ New Page", HitAction::NewEmptyPage),
    ]
}

fn add_hits(hits: &mut Vec<HitZone>, view: &CatalogPage, drawer: Rect) {
    if let Some(buttons) = view.tools() {
        for (r, (_, action)) in buttons.into_iter().zip(tools()) {
            hits.push(HitZone {
                rect: r.offset(drawer.x, drawer.y),
                action,
            });
        }
    }
    for index in view.apps() {
        let row = view.app_row(index).unwrap();
        hits.push(HitZone {
            rect: row.offset(drawer.x, drawer.y),
            action: HitAction::AddCatalogApp(index),
        });
    }
    let footer = view.footer.offset(drawer.x, drawer.y);
    Pager::at_right(footer, view.page.count).add_hits(hits, &view.page, HitAction::StepCatalog);
}

pub(super) fn paint(
    p: &mut Painter,
    layout: &ScreenLayout,
    requested: usize,
    catalog: &[AppItem],
    icons: &mut IconStore,
    pal: &Palette,
    hits: &mut Vec<HitZone>,
) {
    let t = layout.typo;
    let drawer = layout.drawer_rect;
    let view = layout.catalog_page(catalog.len(), requested);
    add_hits(hits, &view, drawer);
    if let Some(buttons) = view.tools() {
        for (r, (label, action)) in buttons.into_iter().zip(tools()) {
            let fill = if matches!(action, HitAction::NewFolderCard) {
                pal.accent.alpha(0.32)
            } else {
                pal.card
            };
            p.fill(r, 10., fill);
            p.stroke(r, 10., 1., pal.line);
            p.text(
                label,
                r,
                TextStyle {
                    size: t.drawer_btn_size,
                    weight: 600,
                    align: Align::Center,
                    color: pal.text,
                    wrap: false,
                },
            );
        }
    }
    for idx in view.apps() {
        let app = &catalog[idx];
        let row = view.app_row(idx).unwrap();
        let icon = (row.h - 12.).clamp(28., 36.);
        p.fill(row, 10., pal.card);
        paint_slot_icon_only(
            p,
            &Slot::App(app.clone()),
            rect(row.x + 8., row.cy() - icon * 0.5, icon, icon),
            icons,
            pal,
        );
        let left = row.x + 16. + icon;
        p.text(
            &app.name,
            rect(left, row.y, row.right() - left - 34., row.h),
            TextStyle {
                size: t.drawer_row_title_size,
                weight: 500,
                align: Align::Left,
                color: pal.text,
                wrap: false,
            },
        );
        p.icon(
            '\u{E710}',
            rect(row.right() - 32., row.y, 24., row.h),
            12.,
            pal.accent,
        );
    }
    let mut label = view.footer;
    if view.page.count > 1 {
        let pager = Pager::at_right(view.footer.offset(drawer.x, drawer.y), view.page.count);
        label.w = pager.previous.x - drawer.x - label.x - 8.;
        pager.paint(p, drawer, &view.page, pal);
    }
    let text = if catalog.is_empty() {
        "No apps found".into()
    } else {
        format!("{} installed", catalog.len())
    };
    p.text(
        &text,
        label,
        TextStyle {
            size: t.drawer_section_size,
            weight: 600,
            align: Align::Left,
            color: pal.dim,
            wrap: false,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use deck_core::layout::ScreenLayoutOptions;

    #[test]
    fn visible_drawer_hits_are_absolute_nonoverlapping_and_page_in_both_directions() {
        for (w, h, ts) in [(640., 460., 2.25), (1366., 768., 1.5), (3840., 2160., 1.)] {
            let layout = ScreenLayout::compute_with_options(
                w,
                h,
                ScreenLayoutOptions {
                    text_scale: ts,
                    bottom_inset: 145.,
                    show_dock: false,
                    ..Default::default()
                },
            );
            let drawer = layout.drawer_rect;
            let mut rows = Vec::new();
            for requested in 0..layout.catalog_page(127, 0).page.count {
                let view = layout.catalog_page(127, requested);
                let mut zones = Vec::new();
                add_hits(&mut zones, &view, drawer);
                assert_eq!(
                    zones
                        .iter()
                        .filter(|z| z.action == HitAction::NewFolderCard)
                        .count(),
                    usize::from(requested == 0)
                );
                for direction in [-1, 1] {
                    assert_eq!(
                        zones
                            .iter()
                            .any(|z| z.action == HitAction::StepCatalog(direction)),
                        view.page.step(direction) != requested
                    );
                }
                for zone in &zones {
                    let point = (zone.rect.cx(), zone.rect.cy());
                    assert!(drawer.contains(point.0, point.1));
                    assert_eq!(
                        zones
                            .iter()
                            .filter(|other| other.rect.contains(point.0, point.1))
                            .count(),
                        1
                    );
                    if let HitAction::AddCatalogApp(i) = zone.action {
                        assert_eq!(
                            zone.rect,
                            view.app_row(i).unwrap().offset(drawer.x, drawer.y)
                        );
                        rows.push(i);
                    }
                }
            }
            assert_eq!(rows, (0..127).collect::<Vec<_>>());
        }
    }

    #[test]
    fn empty_catalog_still_has_all_tools_but_no_phantom_app_or_arrows() {
        let layout = ScreenLayout::compute(800., 600., 8, 4, 56., 0, 1);
        let mut hits = Vec::new();
        add_hits(
            &mut hits,
            &layout.catalog_page(0, usize::MAX),
            layout.drawer_rect,
        );
        assert_eq!(hits.len(), 4);
        for action in [
            HitAction::NewEmptyPage,
            HitAction::AddCustomFile,
            HitAction::SmartGroupFolders,
            HitAction::NewFolderCard,
        ] {
            assert!(hits.iter().any(|z| z.action == action));
        }
    }
}
