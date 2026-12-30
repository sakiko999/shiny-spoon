//! Bento page composition and the visual lifetime of expanded folder cards.

use super::{
    paint_delete_badge, paint_delete_badge_small, paint_slot_icon_only, Hasher64, Scene, TileVisual,
};
use crate::icons::{monogram_colors, IconStore};
use crate::text::{snap_dip, LabelTone};
use deck_core::layout::pack_page_slots;
use deck_core::model::{AppItem, Board, FolderSize, ItemLocation, Slot};
use smooth_compose::glass::{fade, go, put, scale, span, ui_color};
use smooth_compose::{Align, Gfx, Layer, TextStyle};
use smooth_motion::{Motion, Spring};
use smooth_shapes::color::Color;
use smooth_shapes::rect;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use windows::core::h;
use windows::UI::Composition::{AnimationIterationBehavior, ContainerVisual, SpriteVisual};
use windows_numerics::{Vector2, Vector3};

/// Same-screen multi-folder Bento card with a frosted background layer and directly clickable child app tiles.
pub(super) struct FolderCardVisual {
    outer: ContainerVisual,
    jiggle: ContainerVisual,
    halo: SpriteVisual,
    bg_layer: Layer,
    children_root: ContainerVisual,
    pub(super) children: HashMap<String, TileVisual>,
    size_dip: (f32, f32),
    scale: f32,
    pos_px: (f32, f32),
    is_jiggling: bool,
    pub(super) bg_sig: u64,
}

impl FolderCardVisual {
    fn new(gfx: &Rc<Gfx>, w_dip: f32, h_dip: f32, scale: f32) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let outer = c.CreateContainerVisual()?;
        let jiggle = c.CreateContainerVisual()?;
        let halo = c.CreateSpriteVisual()?;
        let bg_layer = gfx.layer()?;
        let children_root = c.CreateContainerVisual()?;

        halo.SetBrush(&c.CreateColorBrushWithColor(ui_color(Color::WHITE.alpha(0.0)))?)?;
        halo.SetOpacity(0.0)?;

        jiggle.Children()?.InsertAtTop(&halo)?;
        jiggle.Children()?.InsertAtTop(&bg_layer.visual)?;
        jiggle.Children()?.InsertAtTop(&children_root)?;
        outer.Children()?.InsertAtTop(&jiggle)?;

        let mut card = Self {
            outer,
            jiggle,
            halo,
            bg_layer,
            children_root,
            children: HashMap::new(),
            size_dip: (0.0, 0.0),
            scale: 0.0,
            pos_px: (f32::MIN, f32::MIN),
            is_jiggling: false,
            bg_sig: 0,
        };
        card.resize(w_dip, h_dip, scale);
        Ok(card)
    }

    fn resize(&mut self, w_dip: f32, h_dip: f32, scale: f32) {
        let w_s = snap_dip(w_dip.max(1.0), scale);
        let h_s = snap_dip(h_dip.max(1.0), scale);
        if (self.size_dip.0 - w_s).abs() < 0.05
            && (self.size_dip.1 - h_s).abs() < 0.05
            && (self.scale - scale).abs() < 0.001
        {
            return;
        }
        self.size_dip = (w_s, h_s);
        self.scale = scale;
        self.bg_sig = 0;
        let (pw, ph) = ((w_s * scale).round(), (h_s * scale).round());
        let _ = self.outer.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.jiggle.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.jiggle.SetCenterPoint(Vector3 {
            X: pw * 0.5,
            Y: ph * 0.5,
            Z: 0.0,
        });
        let _ = self.children_root.SetSize(Vector2 { X: pw, Y: ph });
        let halo_pad = (6.0 * scale).round();
        let _ = self.halo.SetSize(Vector2 {
            X: pw + halo_pad * 2.0,
            Y: ph + halo_pad * 2.0,
        });
        let _ = self.halo.SetOffset(Vector3 {
            X: -halo_pad,
            Y: -halo_pad,
            Z: 0.0,
        });
        let _ = self.halo.SetCenterPoint(Vector3 {
            X: pw * 0.5 + halo_pad,
            Y: ph * 0.5 + halo_pad,
            Z: 0.0,
        });
    }

    fn set_pos(&mut self, x_px: f32, y_px: f32, spring: Option<Spring>) {
        let rx = x_px.round();
        let ry = y_px.round();
        if (self.pos_px.0 - rx).abs() < 0.5 && (self.pos_px.1 - ry).abs() < 0.5 {
            return;
        }
        let first = self.pos_px.0 == f32::MIN;
        self.pos_px = (rx, ry);
        if first {
            let _ = put(&self.outer, h!("Offset.X"), rx);
            let _ = put(&self.outer, h!("Offset.Y"), ry);
        } else {
            let _ = go(
                &self.outer,
                h!("Offset.X"),
                None,
                rx,
                spring,
                Duration::ZERO,
            );
            let _ = go(
                &self.outer,
                h!("Offset.Y"),
                None,
                ry,
                spring,
                Duration::ZERO,
            );
        }
    }

    fn set_jiggle(&mut self, on: bool, seed: usize) {
        if self.is_jiggling == on {
            return;
        }
        self.is_jiggling = on;
        if on {
            let Ok(c) = self.jiggle.Compositor() else {
                return;
            };
            let Ok(anim) = c.CreateScalarKeyFrameAnimation() else {
                return;
            };
            let deg = 0.6 + ((seed % 4) as f32) * 0.1;
            let _ = anim.InsertKeyFrame(0.0, -deg);
            let _ = anim.InsertKeyFrame(0.5, deg);
            let _ = anim.InsertKeyFrame(1.0, -deg);
            let dur_ms = 310 + (seed % 5) * 20;
            let _ = anim.SetDuration(span(Duration::from_millis(dur_ms as u64)));
            let _ = anim.SetIterationBehavior(AnimationIterationBehavior::Forever);
            let _ = self
                .jiggle
                .StartAnimation(h!("RotationAngleInDegrees"), &anim);
        } else {
            let _ = put(&self.jiggle, h!("RotationAngleInDegrees"), 0.0);
        }
    }

    pub(super) fn set_merge_highlight(&self, on: bool, accent: Color, spring: Option<Spring>) {
        if let Ok(c) = self.halo.Compositor() {
            if let Ok(b) = c.CreateColorBrushWithColor(ui_color(accent.alpha(0.30))) {
                let _ = self.halo.SetBrush(&b);
            }
        }
        let _ = fade(
            &self.halo,
            None,
            if on { 1.0 } else { 0.0 },
            if spring.is_some() {
                Duration::from_millis(120)
            } else {
                Duration::ZERO
            },
            Duration::ZERO,
        );
        let _ = scale(
            &self.jiggle,
            None,
            if on { 1.02 } else { 1.0 },
            spring,
            Duration::ZERO,
        );
    }

    pub(super) fn trigger_bounce(&self, motion: Motion) {
        let _ = scale(
            &self.jiggle,
            Some(1.04),
            1.0,
            motion.bounce(),
            Duration::ZERO,
        );
    }
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_pages(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        current_page: usize,
        edit_mode: bool,
        hidden: bool,
        editing_folder_card: Option<(usize, usize)>,
        folder_title_draft: &str,
        dragging_id: Option<&str>,
        motion: Motion,
    ) {
        let _ = self.pages_viewport.SetIsVisible(!hidden);
        if hidden {
            return;
        }
        let k = self.scale;
        let target_x = -(current_page as f32) * self.monitor.w as f32;
        if (self.pages_strip_x - target_x).abs() > 0.5 {
            self.pages_strip_x = target_x;
            self.current_page_visual = current_page;
            let _ = go(
                &self.pages_strip,
                h!("Offset.X"),
                None,
                target_x,
                motion.panel(),
                Duration::ZERO,
            );
        }

        let mut alive_tiles = HashSet::new();
        let mut alive_cards = HashSet::new();
        let pal = self.pal;
        let layout = self.layout.clone();
        let t = layout.typo;
        let wall_tone = self.appearance.wallpaper_tone(&board.background.active);
        let card_tone = LabelTone::for_card(pal.dark);

        for (pi, page) in board.pages.iter().enumerate() {
            // Lazy adjacent-page materialization: only keep current ± 1 pages live in compositor.
            if (pi as isize - current_page as isize).abs() > 1 {
                continue;
            }
            let page_off_x = pi as f32 * self.monitor.w as f32;
            let placed = pack_page_slots(&page.slots, layout.cols, layout.rows);

            for p in placed {
                let slot = &page.slots[p.slot_idx];
                match slot {
                    Slot::Folder(folder) if folder.size.is_expanded() => {
                        let id = self.keys.page(pi, p.slot_idx, &folder.id);
                        alive_cards.insert(id.clone());
                        let card_r = layout.card_rect(&p);
                        let card_w = snap_dip(card_r.w, k);
                        let card_h = snap_dip(card_r.h, k);
                        let is_editing_title = editing_folder_card == Some((pi, p.slot_idx));
                        let is_dragged = dragging_id == Some(id.as_str());

                        let card_vis = if let Some(fc) = self.folder_cards.get_mut(&id) {
                            fc
                        } else {
                            let Ok(fc) = FolderCardVisual::new(&self.gfx, card_w, card_h, k) else {
                                continue;
                            };
                            let _ = self
                                .pages_strip
                                .Children()
                                .and_then(|kids| kids.InsertAtTop(&fc.outer));
                            self.folder_cards.insert(id.clone(), fc);
                            self.folder_cards.get_mut(&id).unwrap()
                        };

                        card_vis.resize(card_w, card_h, k);
                        card_vis.set_pos(page_off_x + card_r.x * k, card_r.y * k, motion.follow());
                        card_vis.set_jiggle(
                            !motion.reduced && edit_mode && !is_dragged,
                            p.slot_idx + pi * 17,
                        );
                        let _ = card_vis
                            .outer
                            .SetOpacity(if is_dragged { 0.30 } else { 1.0 });

                        let shown_title = if is_editing_title {
                            folder_title_draft
                        } else {
                            &folder.name
                        };
                        let hdr_h = snap_dip(layout.card_header_height(folder.size), k);
                        let mut bh = Hasher64::new();
                        bh.mix_str(shown_title);
                        bh.mix_u64(folder.items.len() as u64);
                        bh.mix_u64(folder.size as u64);
                        bh.mix_bool(edit_mode);
                        bh.mix_bool(is_editing_title);
                        bh.mix_bool(pal.dark);
                        bh.mix_color(pal.accent);
                        bh.mix_color(pal.text);
                        bh.mix_f32(card_w);
                        bh.mix_f32(card_h);
                        bh.mix_f32(hdr_h);
                        bh.mix_f32(k);
                        bh.mix_f32(t.text_scale);
                        let bsig = bh.finish();

                        if card_vis.bg_sig != bsig || card_vis.bg_layer.stale() {
                            card_vis.bg_sig = bsig;
                            let size_lbl = folder.size.short_label();
                            let count_lbl = format!("{}", folder.items.len());
                            let sz_w = (48.0 * t.text_scale.sqrt()).round().clamp(48.0, 78.0);
                            let cnt_w = (26.0 * t.text_scale.sqrt()).round().clamp(26.0, 44.0);
                            let title_size = if folder.size == FolderSize::Strip {
                                t.card_strip_title_size
                            } else {
                                t.card_title_size
                            };
                            let _ = card_vis.bg_layer.paint(card_w, card_h, k, |pt| {
                                let a = pt.area();
                                let rad = 20.0;
                                // Frosted Bento glass card backdrop (single-pass D2D gradient — zero extra DWM pass!).
                                let (c_top, c_bot, rim) = if pal.dark {
                                    (
                                        Color::from_hsl(224.0, 0.24, 0.16).alpha(0.58),
                                        Color::from_hsl(226.0, 0.26, 0.10).alpha(0.66),
                                        Color::WHITE.alpha(0.18),
                                    )
                                } else {
                                    (
                                        Color::WHITE.alpha(0.70),
                                        Color::from_hsl(216.0, 0.28, 0.94).alpha(0.64),
                                        Color::WHITE.alpha(0.86),
                                    )
                                };
                                pt.fill_gradient(a, rad, &[(0.0, c_top), (1.0, c_bot)], false);
                                pt.fill_gradient(
                                    rect(12.0, 1.5, (a.w - 24.0).max(8.0), 1.5),
                                    0.75,
                                    &[
                                        (0.0, Color::WHITE.alpha(0.0)),
                                        (
                                            0.5,
                                            Color::WHITE.alpha(if pal.dark { 0.28 } else { 0.68 }),
                                        ),
                                        (1.0, Color::WHITE.alpha(0.0)),
                                    ],
                                    true,
                                );
                                pt.stroke(a, rad, 1.0, rim);

                                let title_right_pad =
                                    if edit_mode { sz_w + 18.0 } else { cnt_w + 18.0 };
                                let title_x = if edit_mode { 28.0 } else { 14.0 };
                                if is_editing_title {
                                    let tr = rect(
                                        12.0,
                                        4.0,
                                        (a.w - title_right_pad - 12.0).max(40.0),
                                        (hdr_h - 6.0).max(16.0),
                                    );
                                    pt.fill(tr, 7.0, pal.well);
                                    pt.stroke(tr, 7.0, 1.0, pal.accent.alpha(0.8));
                                }

                                pt.text(
                                    shown_title,
                                    rect(
                                        snap_dip(title_x, k),
                                        snap_dip(1.0, k),
                                        (a.w - title_x - title_right_pad).max(20.0),
                                        hdr_h,
                                    ),
                                    TextStyle {
                                        size: title_size,
                                        weight: 600,
                                        align: Align::Left,
                                        color: pal.text,
                                        wrap: false,
                                    },
                                );

                                if edit_mode {
                                    paint_delete_badge(pt, 6.0, (hdr_h - 14.0) * 0.5, pal.bad);
                                    let bh_pill = (hdr_h - 8.0).max(16.0);
                                    let sz_r = rect(
                                        snap_dip(a.w - sz_w - 10.0, k),
                                        snap_dip((hdr_h - bh_pill) * 0.5, k),
                                        sz_w,
                                        bh_pill,
                                    );
                                    pt.fill(sz_r, bh_pill * 0.5, pal.accent.alpha(0.32));
                                    pt.text(
                                        size_lbl,
                                        sz_r,
                                        TextStyle {
                                            size: t.card_badge_size,
                                            weight: 700,
                                            align: Align::Center,
                                            color: pal.text,
                                            wrap: false,
                                        },
                                    );
                                } else {
                                    let bh_pill = (hdr_h - 10.0).max(16.0);
                                    let cr = rect(
                                        snap_dip(a.w - cnt_w - 10.0, k),
                                        snap_dip((hdr_h - bh_pill) * 0.5, k),
                                        cnt_w,
                                        bh_pill,
                                    );
                                    pt.fill(cr, bh_pill * 0.5, pal.track);
                                    pt.text(
                                        &count_lbl,
                                        cr,
                                        TextStyle {
                                            size: t.card_badge_size,
                                            weight: 600,
                                            align: Align::Center,
                                            color: pal.dim,
                                            wrap: false,
                                        },
                                    );
                                }
                            });
                        }

                        // Direct clickable child app tiles inside the card.
                        let cap = folder.size.direct_capacity();
                        let has_overflow = folder.items.len() > cap;
                        let direct_count = if has_overflow {
                            cap.saturating_sub(1)
                        } else {
                            folder.items.len()
                        };
                        let local_card = rect(0.0, 0.0, card_w, card_h);
                        let inner_icon_sz =
                            snap_dip(layout.card_inner_icon_size(local_card, folder.size), k);
                        let mut alive_children = HashSet::new();

                        for idx in 0..direct_count {
                            let item = &folder.items[idx];
                            let cid = self.keys.key(
                                ItemLocation::FolderItem {
                                    page: pi,
                                    folder: p.slot_idx,
                                    item: idx,
                                },
                                &item.id,
                                false,
                            );
                            alive_children.insert(cid.clone());
                            let tr = layout.card_inner_tile_rect(local_card, folder.size, idx);
                            let child_dragged = dragging_id == Some(cid.as_str());
                            let show_label = layout.card_inner_show_label(tr);
                            let iy = snap_dip(
                                if show_label {
                                    4.0
                                } else {
                                    (tr.h - inner_icon_sz) * 0.5
                                },
                                k,
                            );
                            let ir = rect(
                                snap_dip((tr.w - inner_icon_sz) * 0.5, k),
                                iy,
                                inner_icon_sz,
                                inner_icon_sz,
                            );

                            let tv = if let Some(tv) = card_vis.children.get_mut(&cid) {
                                tv
                            } else {
                                let Ok(tv) = TileVisual::new(
                                    &self.gfx,
                                    &self.text_engine,
                                    tr.w,
                                    tr.h,
                                    ir,
                                    k,
                                ) else {
                                    continue;
                                };
                                let _ = card_vis
                                    .children_root
                                    .Children()
                                    .and_then(|kids| kids.InsertAtTop(&tv.outer));
                                card_vis.children.insert(cid.clone(), tv);
                                card_vis.children.get_mut(&cid).unwrap()
                            };
                            tv.resize(tr.w, tr.h, ir, k);
                            tv.set_pos(tr.x * k, tr.y * k, motion.follow());
                            tv.set_jiggle(
                                !motion.reduced && edit_mode && !child_dragged,
                                idx + p.slot_idx * 13,
                                false,
                            );
                            let _ = tv.outer.SetOpacity(if child_dragged { 0.25 } else { 1.0 });

                            let mut ih = Hasher64::new();
                            ih.mix_u64(icons.icon_version(item));
                            ih.mix_bool(edit_mode);
                            ih.mix_bool(child_dragged);
                            ih.mix_bool(pal.dark);
                            ih.mix_f32(inner_icon_sz);
                            ih.mix_f32(k);
                            let isig = ih.finish();
                            if tv.icon_sig != isig || tv.icon_layer.stale() {
                                tv.icon_sig = isig;
                                let s_app = Slot::App(item.clone());
                                let pad = tv.holder_pad_dip;
                                let (hw, hh) = tv.holder_size_dip;
                                let _ = tv.icon_layer.paint(hw, hh, k, |pt| {
                                    let local_ir = rect(pad, pad, inner_icon_sz, inner_icon_sz);
                                    paint_slot_icon_only(pt, &s_app, local_ir, icons, &pal);
                                    if edit_mode && !child_dragged {
                                        paint_delete_badge_small(pt, pad + 1.0, pad + 1.0, pal.bad);
                                    }
                                });
                            }

                            if show_label {
                                let ly = snap_dip(ir.bottom() + 3.0, k);
                                let lh = (tr.h - ly).max(t.card_label_line_h);
                                tv.sync_label(
                                    1.0,
                                    ly,
                                    (tr.w - 2.0).max(12.0),
                                    lh,
                                    &item.name,
                                    t.card_label_size,
                                    t.card_label_line_h,
                                    600,
                                    1,
                                    card_tone,
                                    self.appearance.contrast.map(|c| c.text),
                                );
                            } else {
                                tv.hide_label();
                            }
                        }

                        if has_overflow {
                            let ov_id = format!("__ov_{}", folder.id);
                            alive_children.insert(ov_id.clone());
                            let tr =
                                layout.card_inner_tile_rect(local_card, folder.size, direct_count);
                            let remaining = folder.items.len() - direct_count;
                            let show_label = layout.card_inner_show_label(tr);
                            let iy = snap_dip(
                                if show_label {
                                    4.0
                                } else {
                                    (tr.h - inner_icon_sz) * 0.5
                                },
                                k,
                            );
                            let ir = rect(
                                snap_dip((tr.w - inner_icon_sz) * 0.5, k),
                                iy,
                                inner_icon_sz,
                                inner_icon_sz,
                            );

                            let tv = if let Some(tv) = card_vis.children.get_mut(&ov_id) {
                                tv
                            } else {
                                let Ok(tv) = TileVisual::new(
                                    &self.gfx,
                                    &self.text_engine,
                                    tr.w,
                                    tr.h,
                                    ir,
                                    k,
                                ) else {
                                    continue;
                                };
                                let _ = card_vis
                                    .children_root
                                    .Children()
                                    .and_then(|kids| kids.InsertAtTop(&tv.outer));
                                card_vis.children.insert(ov_id.clone(), tv);
                                card_vis.children.get_mut(&ov_id).unwrap()
                            };
                            tv.resize(tr.w, tr.h, ir, k);
                            tv.set_pos(tr.x * k, tr.y * k, motion.follow());
                            tv.set_jiggle(false, 0, false);

                            let mut oh = Hasher64::new();
                            oh.mix_u64(remaining as u64);
                            for it in folder.items.iter().skip(direct_count).take(4) {
                                oh.mix_u64(icons.icon_version(it));
                            }
                            oh.mix_bool(pal.dark);
                            oh.mix_f32(inner_icon_sz);
                            oh.mix_f32(k);
                            let osig = oh.finish();
                            if tv.icon_sig != osig || tv.icon_layer.stale() {
                                tv.icon_sig = osig;
                                let mini_items: Vec<AppItem> = folder
                                    .items
                                    .iter()
                                    .skip(direct_count)
                                    .take(4)
                                    .cloned()
                                    .collect();
                                let pad = tv.holder_pad_dip;
                                let (hw, hh) = tv.holder_size_dip;
                                let _ = tv.icon_layer.paint(hw, hh, k, |pt| {
                                    let local_ir = rect(pad, pad, inner_icon_sz, inner_icon_sz);
                                    pt.fill(local_ir, local_ir.w * 0.24, pal.well);
                                    pt.stroke(local_ir, local_ir.w * 0.24, 1.0, pal.line);
                                    let ipad = local_ir.w * 0.14;
                                    let gap = local_ir.w * 0.08;
                                    let ms = (local_ir.w - ipad * 2.0 - gap) * 0.5;
                                    for (mi, mit) in mini_items.iter().enumerate() {
                                        let mr = rect(
                                            local_ir.x + ipad + (mi % 2) as f32 * (ms + gap),
                                            local_ir.y + ipad + (mi / 2) as f32 * (ms + gap),
                                            ms,
                                            ms,
                                        );
                                        if let Some(bmp) = icons.get(mit) {
                                            pt.image_fit(&bmp, mr, 0.9);
                                        } else {
                                            let (c1, c2) = monogram_colors(&mit.name);
                                            pt.fill_gradient(
                                                mr,
                                                ms * 0.25,
                                                &[(0.0, c1), (1.0, c2)],
                                                false,
                                            );
                                        }
                                    }
                                });
                            }

                            if show_label {
                                let ly = snap_dip(ir.bottom() + 3.0, k);
                                let lh = (tr.h - ly).max(t.card_label_line_h);
                                let ov_lbl = format!("+{remaining} more");
                                tv.sync_label(
                                    1.0,
                                    ly,
                                    (tr.w - 2.0).max(12.0),
                                    lh,
                                    &ov_lbl,
                                    t.card_label_size,
                                    t.card_label_line_h,
                                    600,
                                    1,
                                    card_tone,
                                    Some(self.appearance.contrast.map_or_else(
                                        || card_tone.secondary_text_color(),
                                        |c| c.text,
                                    )),
                                );
                            } else {
                                tv.hide_label();
                            }
                        }

                        let dead_kids: Vec<String> = card_vis
                            .children
                            .keys()
                            .filter(|cid| !alive_children.contains(*cid))
                            .cloned()
                            .collect();
                        for cid in dead_kids {
                            if let Some(tv) = card_vis.children.remove(&cid) {
                                let _ = card_vis
                                    .children_root
                                    .Children()
                                    .and_then(|kids| kids.Remove(&tv.outer));
                            }
                        }
                    }
                    _ => {
                        let id = self.keys.page(pi, p.slot_idx, slot.id());
                        alive_tiles.insert(id.clone());
                        let cell = layout.placed_rect(&p);
                        let tr = layout.tile_rect_in(cell);
                        let icon_sz = snap_dip(layout.icon_size, k);
                        let icon_r = rect(
                            snap_dip((tr.w - icon_sz) * 0.5, k),
                            snap_dip(6.0, k),
                            icon_sz,
                            icon_sz,
                        );
                        let is_dragged = dragging_id == Some(id.as_str());

                        let entry = if let Some(tv) = self.page_tiles.get_mut(&id) {
                            tv
                        } else {
                            let Ok(tv) = TileVisual::new(
                                &self.gfx,
                                &self.text_engine,
                                tr.w,
                                tr.h,
                                icon_r,
                                k,
                            ) else {
                                continue;
                            };
                            let _ = self
                                .pages_strip
                                .Children()
                                .and_then(|kids| kids.InsertAtTop(&tv.outer));
                            self.page_tiles.insert(id.clone(), tv);
                            self.page_tiles.get_mut(&id).unwrap()
                        };

                        entry.resize(tr.w, tr.h, icon_r, k);
                        entry.set_pos(page_off_x + tr.x * k, tr.y * k, motion.follow());
                        entry.set_jiggle(
                            !motion.reduced && edit_mode && !is_dragged,
                            p.slot_idx + pi * 17,
                            false,
                        );
                        let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

                        let mut ih = Hasher64::new();
                        ih.mix_bool(edit_mode);
                        ih.mix_bool(is_dragged);
                        ih.mix_bool(pal.dark);
                        ih.mix_f32(icon_sz);
                        ih.mix_f32(k);
                        match slot {
                            Slot::App(a) => ih.mix_u64(icons.icon_version(a)),
                            Slot::Folder(f) => {
                                ih.mix_u64(f.items.len() as u64);
                                for a in f.items.iter().take(9) {
                                    ih.mix_u64(icons.icon_version(a));
                                }
                            }
                        }
                        let isig = ih.finish();
                        if entry.icon_sig != isig || entry.icon_layer.stale() {
                            entry.icon_sig = isig;
                            let pad = entry.holder_pad_dip;
                            let (hw, hh) = entry.holder_size_dip;
                            let _ = entry.icon_layer.paint(hw, hh, k, |pt| {
                                let local_ir = rect(pad, pad, icon_sz, icon_sz);
                                paint_slot_icon_only(pt, slot, local_ir, icons, &pal);
                                if edit_mode && !is_dragged {
                                    paint_delete_badge(pt, pad + 1.0, pad + 1.0, pal.bad);
                                }
                            });
                        }

                        let ly = snap_dip(icon_r.bottom() + 5.0, k);
                        let lh = (tr.h - ly).max(t.tile_label_line_h);
                        entry.sync_label(
                            2.0,
                            ly,
                            (tr.w - 4.0).max(16.0),
                            lh,
                            slot.name(),
                            t.tile_label_size,
                            t.tile_label_line_h,
                            600,
                            layout.tile_max_lines,
                            wall_tone,
                            self.appearance.contrast.map(|c| c.text),
                        );
                    }
                }
            }
        }

        // Remove stale/far-page visuals
        let dead_tiles: Vec<String> = self
            .page_tiles
            .keys()
            .filter(|id| !alive_tiles.contains(*id))
            .cloned()
            .collect();
        for id in dead_tiles {
            if let Some(tv) = self.page_tiles.remove(&id) {
                let _ = self
                    .pages_strip
                    .Children()
                    .and_then(|kids| kids.Remove(&tv.outer));
            }
        }

        let dead_cards: Vec<String> = self
            .folder_cards
            .keys()
            .filter(|id| !alive_cards.contains(*id))
            .cloned()
            .collect();
        for id in dead_cards {
            if let Some(fc) = self.folder_cards.remove(&id) {
                let _ = self
                    .pages_strip
                    .Children()
                    .and_then(|kids| kids.Remove(&fc.outer));
            }
        }
    }
}
