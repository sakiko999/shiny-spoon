//! Absolute hit zones belong to a single successful paint. Closing a
//! drawer invalidates the hit zones and its texture signature together.
use super::{HitAction, HitZone, Rect};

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
}
