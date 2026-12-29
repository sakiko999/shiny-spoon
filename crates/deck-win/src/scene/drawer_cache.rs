//! Absolute hit zones belong to a single successful paint. Closing a
//! drawer invalidates the hit zones and its texture signature together.
use super::{HitAction, HitZone, Rect};

pub(super) fn visible_part(control: Rect, body: Rect) -> Option<Rect> {
    let x = control.x.max(body.x);
    let y = control.y.max(body.y);
    let w = control.right().min(body.right()) - x;
    let h = control.bottom().min(body.bottom()) - y;
    (w > 0.0 && h > 0.0).then_some(Rect { x, y, w, h })
}

/// Do not start a drag on a clipped row whose actual track has scrolled away.
pub(super) fn visible_slider(slider: Rect, body: Rect) -> Option<Rect> {
    if body.contains(slider.cx(), slider.cy()) {
        visible_part(slider, body)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct DrawerCache {
    paint: Option<(u64, Rect)>,
    hits: Vec<HitZone>,
    pub(super) slider: Option<Rect>,
    pub(super) max_scroll: f32,
}

impl DrawerCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn adjust_scroll(&self, scroll: &mut f32) -> bool {
        let next = scroll.clamp(0.0, self.max_scroll);
        let changed = next != *scroll;
        *scroll = next;
        changed
    }

    pub(super) fn can_reuse(&self, signature: u64, bounds: Rect, stale: bool) -> bool {
        !stale && self.paint == Some((signature, bounds))
    }

    pub(super) fn publish(
        &mut self,
        signature: u64,
        bounds: Rect,
        hits: Vec<HitZone>,
        slider: Option<Rect>,
        max_scroll: f32,
    ) {
        *self = Self {
            paint: Some((signature, bounds)),
            hits,
            slider,
            max_scroll,
        };
    }

    pub(super) fn action(&self, pt: (f32, f32)) -> Option<HitAction> {
        self.hits
            .iter()
            .rev()
            .find(|zone| zone.rect.contains(pt.0, pt.1))
            .map(|zone| zone.action.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_shapes::rect;

    fn open(cache: &mut DrawerCache, bounds: Rect) {
        let button = HitZone {
            rect: rect(bounds.x + 4., bounds.y + 4., 60., 20.),
            action: HitAction::CloseDrawer,
        };
        let slider = rect(bounds.x + 4., bounds.y + 32., 80., 30.);
        cache.publish(0, bounds, vec![button], Some(slider), 250.);
    }

    #[test]
    fn reopening_the_same_drawer_requires_fresh_controls_even_when_signature_is_zero() {
        let mut cache = DrawerCache::default();
        let bounds = rect(400., 16., 300., 400.);
        for _ in 0..4 {
            assert!(!cache.can_reuse(0, bounds, false));
            open(&mut cache, bounds);
            assert!(cache.can_reuse(0, bounds, false));
            assert_eq!(cache.action((410., 30.)), Some(HitAction::CloseDrawer));
            assert_eq!(cache.max_scroll, 250.);
            assert!(cache.slider.is_some());
            cache.clear();
            assert!(cache.action((410., 30.)).is_none());
            assert_eq!(cache.max_scroll, 0.);
            assert!(cache.slider.is_none());
        }
    }

    #[test]
    fn equal_size_at_another_position_or_new_device_requires_repaint() {
        let mut cache = DrawerCache::default();
        let original = rect(400., 16., 300., 400.);
        open(&mut cache, original);
        assert!(!cache.can_reuse(0, original, true));
        assert!(!cache.can_reuse(1, original, false));
        let moved = original.offset(630., 12.);
        assert!(!cache.can_reuse(0, moved, false));
        open(&mut cache, moved);
        assert_eq!(cache.action((1040., 42.)), Some(HitAction::CloseDrawer));
        assert!(cache.action((410., 30.)).is_none());
        assert_eq!(cache.slider.unwrap().x, 1034.);
    }

    #[test]
    fn resize_or_library_shrink_repairs_scroll_once_without_moving_an_in_range_view() {
        let mut cache = DrawerCache::default();
        let bounds = rect(400., 16., 300., 400.);
        open(&mut cache, bounds);
        let mut offset = 612.;
        assert!(cache.adjust_scroll(&mut offset));
        assert_eq!(offset, 250.);
        assert!(!cache.adjust_scroll(&mut offset));
        offset = 122.;
        assert!(!cache.adjust_scroll(&mut offset));
        assert_eq!(offset, 122.);
        cache.publish(1, bounds, vec![], None, 0.);
        assert!(cache.adjust_scroll(&mut offset));
        assert_eq!(offset, 0.);
        assert!(!cache.adjust_scroll(&mut offset));
    }

    #[test]
    fn scrolled_controls_cannot_capture_header_or_footer_and_invisible_sliders_do_not_drag() {
        let body = rect(10., 70., 300., 160.);
        for top in -5..=260 {
            let control = rect(24., top as f32, 120., 32.);
            let visible = visible_part(control, body);
            let slider = visible_slider(control, body);
            assert_eq!(slider.is_some(), body.contains(control.cx(), control.cy()));
            if let Some(slider) = slider {
                assert_eq!((slider.x, slider.w), (control.x, control.w));
                assert_eq!(Some(slider), visible);
            }
            for y in 0..=260 {
                let y = y as f32;
                assert_eq!(
                    visible.is_some_and(|r| r.contains(48., y)),
                    body.contains(48., y) && control.contains(48., y)
                );
            }
        }
        assert_eq!(
            visible_part(rect(0., 60., 24., 20.), body),
            Some(rect(10., 70., 14., 10.))
        );
        assert!(visible_part(rect(12., 230., 24., 4.), body).is_none());
    }
}
