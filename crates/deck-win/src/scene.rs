use crate::background::BackgroundEngine;
use crate::icons::{monogram_colors, IconStore};
use crate::text::{snap_dip, LabelSpec, LabelTone, TextEngine, TextSurface, TwoPartLabelSpec};
use crate::win_util::MonitorInfo;
use deck_core::layout::{
    pack_page_slots, DrawerMetrics, ScreenLayout, ScreenLayoutOptions, Typography,
};
use deck_core::model::{
    AppItem, BackgroundConfig, BackgroundKind, BgQuality, Board, BuiltinPreset, CustomBgType,
    FolderSize, HotkeySpec, ItemLocation, MotionSpeedPref, MotionStylePref, Slot, ThemeMode,
};
use deck_core::search::SearchResult;
use deck_core::store::format_hotkey;
use smooth_compose::effect::Effect;
use smooth_compose::glass::{fade, go, put, scale, span, ui_color};
use smooth_compose::parts::Caret;
use smooth_compose::play::{bloom, dip, hop, Held};
use smooth_compose::{
    Align, Backdrop, Bitmap, Gfx, Glass, GlassStyle, Layer, Painter, Shape, TextStyle,
};
use smooth_motion::{Motion, Spring};
use smooth_shapes::color::{rgb, Color, Palette};
use smooth_shapes::{rect, Rect};
use std::collections::{HashMap, HashSet};
use std::hash::Hasher;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{h, Interface};
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationIterationBehavior, CompositionBrush, CompositionEffectSourceParameter,
    ContainerVisual, SpriteVisual, Visual,
};
use windows_numerics::{Vector2, Vector3};

const BADGE_PAD: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum DrawerMode {
    BackgroundStudio,
    AddApp {
        filter: String,
        scroll: usize,
    },
    Settings,
    EditItem {
        loc: ItemLocation,
        name: String,
        target_summary: String,
        icon_path: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitAction {
    ToggleEdit,
    OpenAddDrawer,
    OpenBgDrawer,
    OpenSettingsDrawer,
    CloseOverlay,
    CloseDrawer,
    FocusSearch,
    ClearSearch,
    SelectPage(usize),
    SelectBg(BackgroundKind),
    SetBgQuality(BgQuality),
    UploadBg(CustomBgType),
    DeleteCustomBg(String),
    ToggleParallax,
    AddCatalogApp(usize),
    AddCustomFile,
    NewFolderCard,
    SmartGroupFolders,
    NewEmptyPage,
    SetHotkey(HotkeySpec),
    SetGrid(usize, usize),
    SetUiScale(f32),
    SetMotionStyle(MotionStylePref),
    SetMotionSpeed(MotionSpeedPref),
    SetTheme(ThemeMode),
    ToggleCloseOnLaunch,
    ToggleStartup,
    ToggleTaskbar,
    ToggleTaskbarMagnify,
    RestoreNativeShell,
    PickCustomIcon,
    SaveItemEdit,
    DeleteEditingItem,
    FocusItemName,
    ScrollAddList(i32),
    FolderTitleEdit,
    ContextAction(ContextCmd),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextCmd {
    Open,
    OpenAdmin,
    OpenFolderModal,
    EditItem,
    ToggleEditMode,
    SetFolderSize(FolderSize),
    NewFolderCard,
    SmartGroupFolders,
    RemoveItem,
    MoveToDock,
    NewPage,
    OpenBgStudio,
    OpenSettings,
    RescanApps,
}

#[derive(Clone, Debug)]
pub struct HitZone {
    pub rect: Rect,
    pub action: HitAction,
}

pub struct ContextMenuState {
    pub origin_dip: (f32, f32),
    pub items: Vec<(String, ContextCmd, bool)>,
}

/// Pixel-snap a DIP rectangle to exact physical pixels (matches `fursonek/smooth` surface.rs).
fn px(r: Rect, k: f32) -> Rect {
    let x = (r.x * k).round();
    let y = (r.y * k).round();
    rect(
        x,
        y,
        ((r.right() * k).round() - x).max(1.0),
        ((r.bottom() * k).round() - y).max(1.0),
    )
}

fn shape_close(a: Shape, b: Shape) -> bool {
    (a.rect.x - b.rect.x).abs() < 0.5
        && (a.rect.y - b.rect.y).abs() < 0.5
        && (a.rect.w - b.rect.w).abs() < 0.5
        && (a.rect.h - b.rect.h).abs() < 0.5
        && (a.radius - b.radius).abs() < 0.5
}

fn rect_close(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.1
        && (a.y - b.y).abs() < 0.1
        && (a.w - b.w).abs() < 0.1
        && (a.h - b.h).abs() < 0.1
}

fn tone_code(t: LabelTone) -> u64 {
    match t {
        LabelTone::WallpaperLight => 1,
        LabelTone::WallpaperDarkOnLight => 2,
        LabelTone::CardDark => 3,
        LabelTone::CardLight => 4,
    }
}

struct Hasher64(u64);
impl Hasher64 {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn mix_u64(&mut self, v: u64) {
        self.0 ^= v;
        self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
    }
    fn mix_f32(&mut self, v: f32) {
        self.mix_u64(v.to_bits() as u64);
    }
    fn mix_bool(&mut self, v: bool) {
        self.mix_u64(v as u64);
    }
    fn mix_str(&mut self, s: &str) {
        for b in s.bytes() {
            self.mix_u64(b as u64);
        }
        self.mix_u64(0xff);
    }
    fn mix_color(&mut self, c: Color) {
        self.mix_f32(c.r);
        self.mix_f32(c.g);
        self.mix_f32(c.b);
        self.mix_f32(c.a);
    }
    fn finish(self) -> u64 {
        self.0
    }
}
impl Hasher for Hasher64 {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.mix_u64(b as u64);
        }
    }
}

/// Caches `Glass` visibility and last target `Shape` so idle/unchanged syncs never dirty DWM.
struct TrackedGlass {
    glass: Glass,
    last_shape: Option<Shape>,
    shown: bool,
}

impl TrackedGlass {
    fn new(glass: Glass) -> Self {
        Self {
            glass,
            last_shape: None,
            shown: false,
        }
    }

    fn place(&mut self, r_dip: Rect, radius_dip: f32, k: f32, spring: Option<Spring>) {
        let target = Shape {
            rect: px(r_dip, k),
            radius: (radius_dip * k).round(),
        };
        if !self.shown {
            self.shown = true;
            let _ = self.glass.show();
        }
        if self
            .last_shape
            .is_none_or(|prev| !shape_close(prev, target))
        {
            self.last_shape = Some(target);
            let _ = self.glass.move_to(target, spring);
        }
    }

    fn jump(&mut self, r_dip: Rect, radius_dip: f32, k: f32) {
        let target = Shape {
            rect: px(r_dip, k),
            radius: (radius_dip * k).round(),
        };
        self.shown = true;
        self.last_shape = Some(target);
        let _ = self.glass.show();
        let _ = self.glass.move_to(target, None);
    }

    fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            self.last_shape = None;
            let _ = self.glass.hide();
        }
    }

    fn pop_out(&mut self, time: Duration) {
        if self.shown {
            self.shown = false;
            self.last_shape = None;
            let _ = self.glass.pop_out(time);
        }
    }

    fn invalidate(&mut self) {
        self.last_shape = None;
    }
}

#[derive(Clone)]
struct CachedLabel {
    x_dip: f32,
    y_dip: f32,
    w_dip: f32,
    h_dip: f32,
    text: String,
    font_size: f32,
    line_h: f32,
    weight: u16,
    max_lines: u8,
    tone: LabelTone,
    color: Option<Color>,
}

/// Visual hierarchy for a single app or compact-folder tile:
/// `outer` -> `jiggle` -> `[halo, icon_holder -> icon_layer, label_surface]`
/// Hover/press scales ONLY `icon_holder` so `label_surface` stays 1:1 physical-pixel crisp.
struct TileVisual {
    outer: ContainerVisual,
    jiggle: ContainerVisual,
    halo: SpriteVisual,
    icon_holder: ContainerVisual,
    icon_layer: Layer,
    label_surface: TextSurface,
    size_dip: (f32, f32),
    icon_rect_dip: Rect,
    holder_size_dip: (f32, f32),
    holder_pad_dip: f32,
    scale: f32,
    pos_px: (f32, f32),
    is_jiggling: bool,
    hovered: bool,
    icon_sig: u64,
    label_sig: u64,
    last_label: Option<CachedLabel>,
}

impl TileVisual {
    fn new(
        gfx: &Rc<Gfx>,
        text_engine: &Rc<TextEngine>,
        w_dip: f32,
        h_dip: f32,
        icon_rect_dip: Rect,
        scale: f32,
    ) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let outer = c.CreateContainerVisual()?;
        let jiggle = c.CreateContainerVisual()?;
        let halo = c.CreateSpriteVisual()?;
        let icon_holder = c.CreateContainerVisual()?;
        let icon_layer = gfx.layer()?;
        let label_surface = text_engine.surface()?;
        label_surface.clear();

        halo.SetBrush(&c.CreateColorBrushWithColor(ui_color(Color::WHITE.alpha(0.0)))?)?;
        halo.SetOpacity(0.0)?;

        icon_holder.Children()?.InsertAtTop(&icon_layer.visual)?;
        jiggle.Children()?.InsertAtTop(&halo)?;
        jiggle.Children()?.InsertAtTop(&icon_holder)?;
        jiggle.Children()?.InsertAtTop(&label_surface.visual)?;
        outer.Children()?.InsertAtTop(&jiggle)?;

        let mut tv = Self {
            outer,
            jiggle,
            halo,
            icon_holder,
            icon_layer,
            label_surface,
            size_dip: (0.0, 0.0),
            icon_rect_dip: Rect::default(),
            holder_size_dip: (0.0, 0.0),
            holder_pad_dip: 0.0,
            scale: 0.0,
            pos_px: (f32::MIN, f32::MIN),
            is_jiggling: false,
            hovered: false,
            icon_sig: 0,
            label_sig: 0,
            last_label: None,
        };
        tv.resize(w_dip, h_dip, icon_rect_dip, scale);
        Ok(tv)
    }

    fn resize(&mut self, w_dip: f32, h_dip: f32, icon_rect_dip: Rect, scale: f32) {
        let w_s = snap_dip(w_dip.max(1.0), scale);
        let h_s = snap_dip(h_dip.max(1.0), scale);
        let ir_s = rect(
            snap_dip(icon_rect_dip.x, scale),
            snap_dip(icon_rect_dip.y, scale),
            snap_dip(icon_rect_dip.w.max(1.0), scale),
            snap_dip(icon_rect_dip.h.max(1.0), scale),
        );
        if (self.size_dip.0 - w_s).abs() < 0.05
            && (self.size_dip.1 - h_s).abs() < 0.05
            && rect_close(self.icon_rect_dip, ir_s)
            && (self.scale - scale).abs() < 0.001
        {
            return;
        }
        self.size_dip = (w_s, h_s);
        self.icon_rect_dip = ir_s;
        self.scale = scale;
        self.icon_sig = 0;
        self.label_sig = 0;

        let pw = (w_s * scale).round();
        let ph = (h_s * scale).round();
        let _ = self.outer.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.jiggle.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.jiggle.SetCenterPoint(Vector3 {
            X: pw * 0.5,
            Y: ph * 0.5,
            Z: 0.0,
        });

        let pad_px = (BADGE_PAD * scale).round();
        let ix_px = (ir_s.x * scale).round() - pad_px;
        let iy_px = (ir_s.y * scale).round() - pad_px;
        let iw_px = (ir_s.w * scale).round() + pad_px * 2.0;
        let ih_px = (ir_s.h * scale).round() + pad_px * 2.0;
        self.holder_pad_dip = pad_px / scale;
        self.holder_size_dip = (iw_px / scale, ih_px / scale);

        let _ = self.icon_holder.SetOffset(Vector3 {
            X: ix_px,
            Y: iy_px,
            Z: 0.0,
        });
        let _ = self.icon_holder.SetSize(Vector2 { X: iw_px, Y: ih_px });
        let _ = self.icon_holder.SetCenterPoint(Vector3 {
            X: iw_px * 0.5,
            Y: ih_px * 0.5,
            Z: 0.0,
        });

        let halo_pad = (8.0 * scale).round();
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

    fn set_jiggle(&mut self, on: bool, seed: usize, gentle: bool) {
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
            let deg = if gentle {
                0.75 + ((seed % 4) as f32) * 0.12
            } else {
                1.8 + ((seed % 5) as f32) * 0.22
            };
            let _ = anim.InsertKeyFrame(0.0, -deg);
            let _ = anim.InsertKeyFrame(0.5, deg);
            let _ = anim.InsertKeyFrame(1.0, -deg);
            let dur_ms = (if gentle { 290 } else { 240 }) + (seed % 7) * 18;
            let _ = anim.SetDuration(span(Duration::from_millis(dur_ms as u64)));
            let _ = anim.SetIterationBehavior(AnimationIterationBehavior::Forever);
            let _ = self
                .jiggle
                .StartAnimation(h!("RotationAngleInDegrees"), &anim);
        } else {
            let _ = put(&self.jiggle, h!("RotationAngleInDegrees"), 0.0);
        }
    }

    fn set_merge_highlight(&self, on: bool, accent: Color, spring: Option<Spring>) {
        if let Ok(c) = self.halo.Compositor() {
            if let Ok(b) = c.CreateColorBrushWithColor(ui_color(accent.alpha(0.32))) {
                let _ = self.halo.SetBrush(&b);
            }
        }
        let _ = fade(
            &self.halo,
            None,
            if on { 1.0 } else { 0.0 },
            Duration::from_millis(120),
            Duration::ZERO,
        );
        let _ = scale(
            &self.jiggle,
            None,
            if on { 1.08 } else { 1.0 },
            spring,
            Duration::ZERO,
        );
    }

    fn set_hover(&mut self, hovered: bool, spring: Option<Spring>) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        // Scale ONLY the icon holder so the text label beneath stays 1:1 physical-pixel crisp.
        let _ = scale(
            &self.icon_holder,
            None,
            if hovered { 1.07 } else { 1.0 },
            spring,
            Duration::ZERO,
        );
        // Subtly boost/unboost the tight pill backing on enter/leave (never per pixel!).
        if let Some(ref cl) = self.last_label {
            let spec = LabelSpec {
                text: &cl.text,
                font_size: cl.font_size,
                line_h: cl.line_h,
                weight: cl.weight,
                max_lines: cl.max_lines,
                align: Align::Center,
                tone: cl.tone,
                color: cl.color,
                pill_boost: hovered,
                v_center: false,
            };
            let _ = self
                .label_surface
                .paint_label(cl.w_dip, cl.h_dip, self.scale, &spec);
            self.label_surface.place(cl.x_dip, cl.y_dip, self.scale);
        }
    }

    fn set_pressed(&self, down: bool, spring: Option<Spring>) {
        let target = if down {
            0.91
        } else if self.hovered {
            1.07
        } else {
            1.0
        };
        let _ = scale(&self.icon_holder, None, target, spring, Duration::ZERO);
    }

    fn trigger_hop(&self, motion: Motion) {
        if let Ok(v) = self.jiggle.cast::<Visual>() {
            let _ = hop(&v, 16.0, motion.hop());
        }
    }

    fn trigger_bounce(&self, motion: Motion) {
        let _ = scale(
            &self.jiggle,
            Some(1.14),
            1.0,
            motion.bounce(),
            Duration::ZERO,
        );
    }

    fn trigger_dip(&self, motion: Motion) {
        if let Ok(v) = self.jiggle.cast::<Visual>() {
            let _ = dip(&v, 8.0, motion.bounce());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_label(
        &mut self,
        x_dip: f32,
        y_dip: f32,
        w_dip: f32,
        h_dip: f32,
        text: &str,
        font_size: f32,
        line_h: f32,
        weight: u16,
        max_lines: u8,
        tone: LabelTone,
        color: Option<Color>,
    ) {
        let x_s = snap_dip(x_dip, self.scale);
        let y_s = snap_dip(y_dip, self.scale);
        let w_s = snap_dip(w_dip.max(1.0), self.scale);
        let h_s = snap_dip(h_dip.max(1.0), self.scale);

        let mut lh = Hasher64::new();
        lh.mix_str(text);
        lh.mix_f32(x_s);
        lh.mix_f32(y_s);
        lh.mix_f32(w_s);
        lh.mix_f32(h_s);
        lh.mix_f32(font_size);
        lh.mix_f32(line_h);
        lh.mix_u64(weight as u64);
        lh.mix_u64(max_lines as u64);
        lh.mix_u64(tone_code(tone));
        lh.mix_bool(self.hovered);
        lh.mix_f32(self.scale);
        if let Some(c) = color {
            lh.mix_bool(true);
            lh.mix_color(c);
        } else {
            lh.mix_bool(false);
        }
        let sig = lh.finish();

        if self.label_sig != sig || self.label_surface.stale() {
            self.label_sig = sig;
            let spec = LabelSpec {
                text,
                font_size,
                line_h,
                weight,
                max_lines,
                align: Align::Center,
                tone,
                color,
                pill_boost: self.hovered,
                v_center: false,
            };
            let _ = self.label_surface.paint_label(w_s, h_s, self.scale, &spec);
            self.label_surface.place(x_s, y_s, self.scale);
            self.last_label = Some(CachedLabel {
                x_dip: x_s,
                y_dip: y_s,
                w_dip: w_s,
                h_dip: h_s,
                text: text.to_string(),
                font_size,
                line_h,
                weight,
                max_lines,
                tone,
                color,
            });
        }
    }

    fn hide_label(&mut self) {
        if self.last_label.is_some() || self.label_sig != 0 {
            self.last_label = None;
            self.label_sig = 0;
            self.label_surface.clear();
        }
    }
}

/// Same-screen multi-folder Bento card with a frosted background layer and directly clickable child app tiles.
struct FolderCardVisual {
    outer: ContainerVisual,
    jiggle: ContainerVisual,
    halo: SpriteVisual,
    bg_layer: Layer,
    children_root: ContainerVisual,
    children: HashMap<String, TileVisual>,
    size_dip: (f32, f32),
    scale: f32,
    pos_px: (f32, f32),
    is_jiggling: bool,
    bg_sig: u64,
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

    fn set_merge_highlight(&self, on: bool, accent: Color, spring: Option<Spring>) {
        if let Ok(c) = self.halo.Compositor() {
            if let Ok(b) = c.CreateColorBrushWithColor(ui_color(accent.alpha(0.30))) {
                let _ = self.halo.SetBrush(&b);
            }
        }
        let _ = fade(
            &self.halo,
            None,
            if on { 1.0 } else { 0.0 },
            Duration::from_millis(120),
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

    fn trigger_bounce(&self, motion: Motion) {
        let _ = scale(
            &self.jiggle,
            Some(1.04),
            1.0,
            motion.bounce(),
            Duration::ZERO,
        );
    }
}

pub struct Scene {
    pub gfx: Rc<Gfx>,
    text_engine: Rc<TextEngine>,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    pub bg: BackgroundEngine,
    pub monitor: MonitorInfo,
    /// Effective coordinate scale = `monitor.scale * ui_scale`.
    pub scale: f32,
    /// Windows 11 Accessibility Text Size multiplier (`1.0..=2.25`).
    pub text_scale: f32,
    /// Bottom DIP inset reserved for the floating Glass Taskbar (`0.0` when disabled).
    pub bottom_inset: f32,
    /// Whether the legacy in-desktop dock pill is shown (`false` when Glass Taskbar is active).
    pub show_dock: bool,
    /// Whether the top-right close button is shown (`false` in persistent Desktop mode).
    pub show_close_btn: bool,
    pub pal: Palette,
    style_surface: GlassStyle,
    style_over: GlassStyle,

    // Chrome (all using cheap single-pass translucent style_surface — zero extra HostBackdropBlur!)
    chrome_root: ContainerVisual,
    search_glass: TrackedGlass,
    search_layer: Layer,
    search_sig: u64,
    search_caret: Caret,
    edit_glass: TrackedGlass,
    edit_layer: Layer,
    edit_sig: u64,
    add_glass: TrackedGlass,
    add_layer: Layer,
    add_sig: u64,
    bg_glass: TrackedGlass,
    bg_layer: Layer,
    bg_sig: u64,
    settings_glass: TrackedGlass,
    settings_layer: Layer,
    settings_sig: u64,
    close_glass: TrackedGlass,
    close_layer: Layer,
    close_sig: u64,

    // Pages
    pages_viewport: ContainerVisual,
    pages_strip: ContainerVisual,
    page_tiles: HashMap<String, TileVisual>,
    folder_cards: HashMap<String, FolderCardVisual>,
    dock_glass: TrackedGlass,
    dock_tiles_root: ContainerVisual,
    dock_tiles: HashMap<String, TileVisual>,
    dots_glass: TrackedGlass,
    dots_layer: Layer,
    dots_sig: u64,

    // Search results overlay
    search_root: ContainerVisual,
    search_tiles: Vec<(String, TileVisual)>,
    search_results_sig: u64,

    // Folder modal (uses single in-window BackdropBrush blur only while visible!)
    folder_dim: SpriteVisual,
    folder_glass: TrackedGlass,
    folder_header: Layer,
    folder_header_sig: u64,
    folder_caret: Caret,
    folder_tiles_root: ContainerVisual,
    folder_tiles: HashMap<String, TileVisual>,
    folder_open: bool,

    // Right slide-in scrollable drawer
    drawer_glass: TrackedGlass,
    drawer_layer: Layer,
    drawer_sig: u64,
    drawer_caret: Caret,
    drawer_open: bool,
    pub drawer_max_scroll: f32,

    // Context menu
    menu_glass: TrackedGlass,
    menu_layer: Layer,
    menu_sig: u64,
    menu_hits_cache: Vec<HitZone>,
    drawer_hits_cache: Vec<HitZone>,
    drawer_slider_cache: Option<Rect>,

    // Drag & FX layers
    drag_layer: ContainerVisual,
    held: Option<Held>,
    fx_layer: ContainerVisual,
    fx_items: Vec<(ContainerVisual, Instant)>,

    pub hits: Vec<HitZone>,
    pub dim_slider_rect: Option<Rect>,
    pub layout: ScreenLayout,
    current_page_visual: usize,
    pages_strip_x: f32,
    last_hovered_key: Option<String>,
    last_merge_key: Option<String>,
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        overlay_hwnd: isize,
        m: MonitorInfo,
        dark: bool,
        board: &Board,
        text_scale: f32,
        bottom_inset: f32,
        show_dock: bool,
        show_close_btn: bool,
    ) -> windows::core::Result<Self> {
        let gfx = Gfx::new()?;
        if !gfx.shared.has_family("Segoe UI Variable Text") {
            gfx.shared.set_family("Segoe UI");
        }
        let text_engine = TextEngine::new(&gfx)?;

        let c = &gfx.compositor;
        let target = unsafe {
            c.cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(crate::win_util::hwnd(overlay_hwnd), false)?
        };
        let root = c.CreateContainerVisual()?;
        let (pw, ph) = (m.w as f32, m.h as f32);
        root.SetSize(Vector2 { X: pw, Y: ph })?;
        target.SetRoot(&root)?;

        let scale = (m.scale * board.settings.ui_scale).clamp(0.75, 4.5);
        let text_scale = text_scale.clamp(1.0, 2.25);
        let bg = BackgroundEngine::new(&gfx, m.w as u32, m.h as u32, scale)?;
        root.Children()?.InsertAtTop(&bg.root)?;

        let accent = bg.accent_color.unwrap_or_else(|| rgb(0x529dff));
        let pal = Palette::new(dark, accent, 0.72);
        let style_surface = make_surface_style(&gfx, scale)?;
        let style_over = make_overlay_style(&gfx, scale)?;

        let (dw, dh) = m.dip_size_with_ui(board.settings.ui_scale);
        let layout = ScreenLayout::compute_with_options(
            dw,
            dh,
            ScreenLayoutOptions {
                cols: board.settings.cols,
                rows: board.settings.rows,
                icon_size: board.settings.icon_size,
                dock_len: board.dock.len(),
                page_count: board.pages.len(),
                text_scale,
                bottom_inset,
                show_dock,
                show_close_btn,
            },
        );

        let make_glass = |over: bool| -> windows::core::Result<TrackedGlass> {
            let g = Glass::new(&gfx, (pw, ph))?;
            if over {
                g.style(&style_over, &overlay_palette(&pal))?;
            } else {
                g.style(&style_surface, &surface_palette(&pal))?;
            }
            Ok(TrackedGlass::new(g))
        };

        let pages_viewport = c.CreateContainerVisual()?;
        pages_viewport.SetSize(Vector2 { X: pw, Y: ph })?;
        pages_viewport.SetCenterPoint(Vector3 {
            X: pw * 0.5,
            Y: ph * 0.5,
            Z: 0.0,
        })?;
        let pages_strip = c.CreateContainerVisual()?;
        pages_strip.SetSize(Vector2 {
            X: pw * 24.0,
            Y: ph,
        })?;
        pages_viewport.Children()?.InsertAtTop(&pages_strip)?;
        root.Children()?.InsertAtTop(&pages_viewport)?;

        let search_root = c.CreateContainerVisual()?;
        search_root.SetSize(Vector2 { X: pw, Y: ph })?;
        search_root.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&search_root)?;

        let chrome_root = c.CreateContainerVisual()?;
        chrome_root.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&chrome_root)?;

        let search_glass = make_glass(false)?;
        let search_layer = gfx.layer()?;
        let search_caret = Caret::new(&gfx, pal.accent)?;
        search_caret.visual.SetIsVisible(false)?;
        search_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&search_layer.visual)?;
        search_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&search_caret.visual)?;
        chrome_root
            .Children()?
            .InsertAtTop(&search_glass.glass.root)?;

        let edit_glass = make_glass(false)?;
        let edit_layer = gfx.layer()?;
        edit_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&edit_layer.visual)?;
        chrome_root
            .Children()?
            .InsertAtTop(&edit_glass.glass.root)?;

        let add_glass = make_glass(false)?;
        let add_layer = gfx.layer()?;
        add_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&add_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&add_glass.glass.root)?;

        let bg_glass = make_glass(false)?;
        let bg_layer = gfx.layer()?;
        bg_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&bg_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&bg_glass.glass.root)?;

        let settings_glass = make_glass(false)?;
        let settings_layer = gfx.layer()?;
        settings_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&settings_layer.visual)?;
        chrome_root
            .Children()?
            .InsertAtTop(&settings_glass.glass.root)?;

        let close_glass = make_glass(false)?;
        let close_layer = gfx.layer()?;
        close_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&close_layer.visual)?;
        chrome_root
            .Children()?
            .InsertAtTop(&close_glass.glass.root)?;

        let dots_glass = make_glass(false)?;
        let dots_layer = gfx.layer()?;
        dots_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&dots_layer.visual)?;
        root.Children()?.InsertAtTop(&dots_glass.glass.root)?;

        let dock_glass = make_glass(false)?;
        let dock_tiles_root = c.CreateContainerVisual()?;
        dock_tiles_root.SetSize(Vector2 { X: pw, Y: ph })?;
        dock_glass
            .glass
            .above
            .Children()?
            .InsertAtTop(&dock_tiles_root)?;
        root.Children()?.InsertAtTop(&dock_glass.glass.root)?;

        let folder_dim = c.CreateSpriteVisual()?;
        folder_dim.SetSize(Vector2 { X: pw, Y: ph })?;
        folder_dim.SetBrush(&c.CreateColorBrushWithColor(ui_color(Color::BLACK.alpha(0.42)))?)?;
        folder_dim.SetOpacity(0.0)?;
        folder_dim.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&folder_dim)?;

        let folder_glass = make_glass(true)?;
        let folder_header = gfx.layer()?;
        let folder_caret = Caret::new(&gfx, pal.accent)?;
        folder_caret.visual.SetIsVisible(false)?;
        let folder_tiles_root = c.CreateContainerVisual()?;
        folder_tiles_root.SetSize(Vector2 { X: pw, Y: ph })?;
        folder_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&folder_header.visual)?;
        folder_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&folder_caret.visual)?;
        folder_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&folder_tiles_root)?;
        root.Children()?.InsertAtTop(&folder_glass.glass.root)?;

        let drawer_glass = make_glass(true)?;
        let drawer_layer = gfx.layer()?;
        let drawer_caret = Caret::new(&gfx, pal.accent)?;
        drawer_caret.visual.SetIsVisible(false)?;
        drawer_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&drawer_layer.visual)?;
        drawer_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&drawer_caret.visual)?;
        root.Children()?.InsertAtTop(&drawer_glass.glass.root)?;

        let menu_glass = make_glass(true)?;
        let menu_layer = gfx.layer()?;
        menu_glass
            .glass
            .content
            .Children()?
            .InsertAtTop(&menu_layer.visual)?;
        root.Children()?.InsertAtTop(&menu_glass.glass.root)?;

        let fx_layer = c.CreateContainerVisual()?;
        fx_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&fx_layer)?;

        let drag_layer = c.CreateContainerVisual()?;
        drag_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&drag_layer)?;

        let mut scene = Self {
            gfx,
            text_engine,
            _target: target,
            root,
            bg,
            monitor: m,
            scale,
            text_scale,
            bottom_inset,
            show_dock,
            show_close_btn,
            pal,
            style_surface,
            style_over,
            chrome_root,
            search_glass,
            search_layer,
            search_sig: 0,
            search_caret,
            edit_glass,
            edit_layer,
            edit_sig: 0,
            add_glass,
            add_layer,
            add_sig: 0,
            bg_glass,
            bg_layer,
            bg_sig: 0,
            settings_glass,
            settings_layer,
            settings_sig: 0,
            close_glass,
            close_layer,
            close_sig: 0,
            pages_viewport,
            pages_strip,
            page_tiles: HashMap::new(),
            folder_cards: HashMap::new(),
            dock_glass,
            dock_tiles_root,
            dock_tiles: HashMap::new(),
            dots_glass,
            dots_layer,
            dots_sig: 0,
            search_root,
            search_tiles: Vec::new(),
            search_results_sig: 0,
            folder_dim,
            folder_glass,
            folder_header,
            folder_header_sig: 0,
            folder_caret,
            folder_tiles_root,
            folder_tiles: HashMap::new(),
            folder_open: false,
            drawer_glass,
            drawer_layer,
            drawer_sig: 0,
            drawer_caret,
            drawer_open: false,
            drawer_max_scroll: 0.0,
            menu_glass,
            menu_layer,
            menu_sig: 0,
            menu_hits_cache: Vec::new(),
            drawer_hits_cache: Vec::new(),
            drawer_slider_cache: None,
            drag_layer,
            held: None,
            fx_layer,
            fx_items: Vec::new(),
            hits: Vec::new(),
            dim_slider_rect: None,
            layout,
            current_page_visual: 0,
            pages_strip_x: 0.0,
            last_hovered_key: None,
            last_merge_key: None,
        };
        scene
            .bg
            .apply(&board.background, board.settings.bg_quality, dark);
        scene.refresh_palette(dark);
        Ok(scene)
    }

    /// Share the process `Gfx` instance with `TaskbarUi` so both windows share one Compositor.
    pub fn gfx(&self) -> Rc<Gfx> {
        self.gfx.clone()
    }

    /// Share the crisp DirectWrite + Direct2D `TextEngine` with `TaskbarUi`.
    #[allow(dead_code)]
    pub fn text_engine(&self) -> Rc<TextEngine> {
        self.text_engine.clone()
    }

    /// Pause or resume the animated background GPU worker (e.g. during fullscreen games or lock screen).
    pub fn set_background_paused(&mut self, paused: bool) {
        self.bg.set_visible(!paused);
    }

    /// Release transient D2D/WARP caches across both `Gfx` and `TextEngine`.
    pub fn trim(&self) {
        self.gfx.trim();
        self.text_engine.trim();
    }

    /// Recover from a GPU/display device reset and invalidate all cached surfaces.
    pub fn recover_devices(&mut self) -> bool {
        let a = self.gfx.recover();
        let b = self.text_engine.recover();
        if a || b {
            self.invalidate_all_paints();
            true
        } else {
            false
        }
    }

    /// Update Desktop/Overlay chrome and taskbar inset dynamically.
    pub fn set_shell_state(
        &mut self,
        bottom_inset: f32,
        show_dock: bool,
        show_close_btn: bool,
        board: &Board,
    ) {
        if (self.bottom_inset - bottom_inset).abs() < 0.25
            && self.show_dock == show_dock
            && self.show_close_btn == show_close_btn
        {
            return;
        }
        self.bottom_inset = bottom_inset;
        self.show_dock = show_dock;
        self.show_close_btn = show_close_btn;
        self.recompute_layout(board);
        self.invalidate_all_paints();
    }

    /// Update Windows 11 Accessibility Text Size (`1.0..=2.25`) dynamically on `WM_SETTINGCHANGE`.
    pub fn set_text_scale(&mut self, text_scale: f32, board: &Board) {
        let clamped = text_scale.clamp(1.0, 2.25);
        if (self.text_scale - clamped).abs() <= 0.005 {
            return;
        }
        self.text_scale = clamped;
        self.recompute_layout(board);
        self.invalidate_all_paints();
    }

    pub fn invalidate_all_paints(&mut self) {
        self.search_sig = 0;
        self.edit_sig = 0;
        self.add_sig = 0;
        self.bg_sig = 0;
        self.settings_sig = 0;
        self.close_sig = 0;
        self.dots_sig = 0;
        self.folder_header_sig = 0;
        self.drawer_sig = 0;
        self.menu_sig = 0;
        self.search_results_sig = 0;
        for t in self.page_tiles.values_mut() {
            t.icon_sig = 0;
            t.label_sig = 0;
        }
        for fc in self.folder_cards.values_mut() {
            fc.bg_sig = 0;
            for t in fc.children.values_mut() {
                t.icon_sig = 0;
                t.label_sig = 0;
            }
        }
        for t in self.dock_tiles.values_mut() {
            t.icon_sig = 0;
            t.label_sig = 0;
        }
        for t in self.folder_tiles.values_mut() {
            t.icon_sig = 0;
            t.label_sig = 0;
        }
        for g in [
            &mut self.search_glass,
            &mut self.edit_glass,
            &mut self.add_glass,
            &mut self.bg_glass,
            &mut self.settings_glass,
            &mut self.close_glass,
            &mut self.dots_glass,
            &mut self.dock_glass,
            &mut self.folder_glass,
            &mut self.drawer_glass,
            &mut self.menu_glass,
        ] {
            g.invalidate();
        }
    }

    pub fn refresh_palette(&mut self, dark: bool) {
        let accent = self.bg.accent_color.unwrap_or_else(|| rgb(0x529dff));
        let pal = Palette::new(dark, accent, 0.72);
        self.pal = pal;
        if let Ok(st) = make_surface_style(&self.gfx, self.scale) {
            self.style_surface = st;
        }
        if let Ok(st) = make_overlay_style(&self.gfx, self.scale) {
            self.style_over = st;
        }
        let sp = surface_palette(&self.pal);
        let op = overlay_palette(&self.pal);
        for g in [
            &self.search_glass,
            &self.edit_glass,
            &self.add_glass,
            &self.bg_glass,
            &self.settings_glass,
            &self.close_glass,
            &self.dots_glass,
            &self.dock_glass,
        ] {
            let _ = g.glass.style(&self.style_surface, &sp);
        }
        for g in [&self.folder_glass, &self.drawer_glass, &self.menu_glass] {
            let _ = g.glass.style(&self.style_over, &op);
        }
        self.invalidate_all_paints();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resize(
        &mut self,
        m: MonitorInfo,
        board: &Board,
        dark: bool,
        text_scale: f32,
        bottom_inset: f32,
        show_dock: bool,
        show_close_btn: bool,
    ) {
        self.monitor = m;
        self.text_scale = text_scale.clamp(1.0, 2.25);
        self.bottom_inset = bottom_inset;
        self.show_dock = show_dock;
        self.show_close_btn = show_close_btn;
        self.scale = (m.scale * board.settings.ui_scale).clamp(0.75, 4.5);

        let (pw, ph) = (m.w as f32, m.h as f32);
        let _ = self.root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.chrome_root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.pages_viewport.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.pages_viewport.SetCenterPoint(Vector3 {
            X: pw * 0.5,
            Y: ph * 0.5,
            Z: 0.0,
        });
        let _ = self.pages_strip.SetSize(Vector2 {
            X: pw * 24.0,
            Y: ph,
        });
        let _ = self.search_root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.dock_tiles_root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.folder_dim.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.folder_tiles_root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.fx_layer.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.drag_layer.SetSize(Vector2 { X: pw, Y: ph });
        for g in [
            &self.search_glass,
            &self.edit_glass,
            &self.add_glass,
            &self.bg_glass,
            &self.settings_glass,
            &self.close_glass,
            &self.dots_glass,
            &self.dock_glass,
            &self.folder_glass,
            &self.drawer_glass,
            &self.menu_glass,
        ] {
            let _ = g.glass.resize_overlay(pw, ph);
        }
        self.bg.resize(
            m.w as u32,
            m.h as u32,
            self.scale,
            &board.background,
            board.settings.bg_quality,
            dark,
        );
        self.refresh_palette(dark);
        self.recompute_layout(board);
        self.pages_strip_x = -(self.current_page_visual as f32) * m.w as f32;
        let _ = put(&self.pages_strip, h!("Offset.X"), self.pages_strip_x);
    }

    pub fn recompute_layout(&mut self, board: &Board) {
        self.scale = (self.monitor.scale * board.settings.ui_scale).clamp(0.75, 4.5);
        let (dw, dh) = self.monitor.dip_size_with_ui(board.settings.ui_scale);
        self.layout = ScreenLayout::compute_with_options(
            dw,
            dh,
            ScreenLayoutOptions {
                cols: board.settings.cols,
                rows: board.settings.rows,
                icon_size: board.settings.icon_size,
                dock_len: board.dock.len(),
                page_count: board.pages.len(),
                text_scale: self.text_scale,
                bottom_inset: self.bottom_inset,
                show_dock: self.show_dock,
                show_close_btn: self.show_close_btn,
            },
        );
    }

    pub fn animate_open(&mut self, motion: Motion) {
        self.bg.set_visible(true);
        let _ = fade(
            &self.root,
            Some(0.0),
            1.0,
            motion.content_in(),
            Duration::ZERO,
        );
        let _ = scale(
            &self.pages_viewport,
            Some(1.05),
            1.0,
            motion.panel(),
            Duration::ZERO,
        );
        if self.show_dock {
            let _ = go(
                &self.dock_glass.glass.root,
                h!("Offset.Y"),
                Some(48.0 * self.scale),
                0.0,
                motion.panel(),
                Duration::ZERO,
            );
        }
        let _ = fade(
            &self.chrome_root,
            Some(0.0),
            1.0,
            motion.content_in(),
            Duration::from_millis(24),
        );
    }

    #[allow(dead_code)]
    pub fn animate_close(&mut self, motion: Motion) -> Duration {
        let d = motion.content_out().max(Duration::from_millis(110));
        let _ = fade(&self.root, None, 0.0, d, Duration::ZERO);
        let _ = scale(
            &self.pages_viewport,
            None,
            1.03,
            motion.retreat(),
            Duration::ZERO,
        );
        if self.show_dock {
            let _ = go(
                &self.dock_glass.glass.root,
                h!("Offset.Y"),
                None,
                28.0 * self.scale,
                motion.retreat(),
                Duration::ZERO,
            );
        }
        d
    }

    pub fn apply_background(&mut self, cfg: &BackgroundConfig, quality: BgQuality, dark: bool) {
        self.bg.apply(cfg, quality, dark);
        self.refresh_palette(dark);
    }

    pub fn gc_fx(&mut self, now: Instant) {
        let _ = self.folder_glass.glass.tick(now);
        let _ = self.drawer_glass.glass.tick(now);
        let _ = self.menu_glass.glass.tick(now);
        let mut keep = Vec::new();
        for (v, end) in self.fx_items.drain(..) {
            if now >= end {
                if let Ok(kids) = self.fx_layer.Children() {
                    let _ = kids.Remove(&v);
                }
            } else {
                keep.push((v, end));
            }
        }
        self.fx_items = keep;
    }

    pub fn has_pending_fx(&self) -> bool {
        !self.fx_items.is_empty()
            || self.folder_glass.glass.leaving()
            || self.drawer_glass.glass.leaving()
            || self.menu_glass.glass.leaving()
    }

    pub fn spawn_bloom(
        &mut self,
        r_dip: Rect,
        radius_dip: f32,
        at_dip: (f32, f32),
        motion: Motion,
    ) {
        let k = self.scale;
        let d = motion.bloom();
        if d.is_zero() {
            return;
        }
        if let Ok(v) = bloom(
            &self.gfx,
            r_dip.scale(k),
            radius_dip * k,
            (at_dip.0 * k, at_dip.1 * k),
            self.pal.accent.alpha(0.32),
            d,
        ) {
            let _ = self
                .fx_layer
                .Children()
                .and_then(|kids| kids.InsertAtTop(&v));
            self.fx_items
                .push((v, Instant::now() + d + Duration::from_millis(40)));
        }
    }

    pub fn set_hover(&mut self, key: Option<String>, motion: Motion) {
        if self.last_hovered_key == key {
            return;
        }
        if let Some(old) = self.last_hovered_key.take() {
            self.apply_hover(&old, false, motion);
        }
        if let Some(ref k) = key {
            self.apply_hover(k, true, motion);
        }
        self.last_hovered_key = key;
    }

    fn find_tile(&self, key: &str) -> Option<&TileVisual> {
        if let Some(t) = self.page_tiles.get(key) {
            return Some(t);
        }
        if let Some(t) = self.dock_tiles.get(key) {
            return Some(t);
        }
        if let Some(t) = self.folder_tiles.get(key) {
            return Some(t);
        }
        for fc in self.folder_cards.values() {
            if let Some(t) = fc.children.get(key) {
                return Some(t);
            }
        }
        self.search_tiles
            .iter()
            .find(|(id, _)| id == key)
            .map(|(_, t)| t)
    }

    fn find_tile_mut(&mut self, key: &str) -> Option<&mut TileVisual> {
        if let Some(t) = self.page_tiles.get_mut(key) {
            return Some(t);
        }
        if let Some(t) = self.dock_tiles.get_mut(key) {
            return Some(t);
        }
        if let Some(t) = self.folder_tiles.get_mut(key) {
            return Some(t);
        }
        for fc in self.folder_cards.values_mut() {
            if let Some(t) = fc.children.get_mut(key) {
                return Some(t);
            }
        }
        self.search_tiles
            .iter_mut()
            .find(|(id, _)| id == key)
            .map(|(_, t)| t)
    }

    fn apply_hover(&mut self, key: &str, on: bool, motion: Motion) {
        if let Some(t) = self.find_tile_mut(key) {
            t.set_hover(on, motion.feedback());
        }
    }

    pub fn set_pressed(&self, key: &str, down: bool, motion: Motion) {
        if let Some(t) = self.find_tile(key) {
            t.set_pressed(down, motion.feedback());
        }
    }

    pub fn trigger_hop(&self, key: &str, motion: Motion) {
        if let Some(t) = self.find_tile(key) {
            t.trigger_hop(motion);
        }
    }

    pub fn trigger_bounce(&self, key: &str, motion: Motion) {
        if let Some(t) = self.find_tile(key) {
            t.trigger_bounce(motion);
        } else if let Some(fc) = self.folder_cards.get(key) {
            fc.trigger_bounce(motion);
        }
    }

    pub fn trigger_dip(&self, key: &str, motion: Motion) {
        if let Some(t) = self.find_tile(key) {
            t.trigger_dip(motion);
        }
    }

    pub fn set_merge_target(&mut self, key: Option<String>, motion: Motion) {
        if self.last_merge_key == key {
            return;
        }
        if let Some(old) = self.last_merge_key.take() {
            if let Some(t) = self.page_tiles.get(&old) {
                t.set_merge_highlight(false, self.pal.accent, motion.feedback());
            } else if let Some(fc) = self.folder_cards.get(&old) {
                fc.set_merge_highlight(false, self.pal.accent, motion.feedback());
            }
        }
        if let Some(ref k) = key {
            if let Some(t) = self.page_tiles.get(k) {
                t.set_merge_highlight(true, self.pal.accent, motion.feedback());
            } else if let Some(fc) = self.folder_cards.get(k) {
                fc.set_merge_highlight(true, self.pal.accent, motion.feedback());
            }
        }
        self.last_merge_key = key;
    }

    pub fn start_drag_visual(
        &mut self,
        slot: &Slot,
        icons: &mut IconStore,
        grip_dip: (f32, f32),
        motion: Motion,
    ) {
        self.stop_drag_visual(motion);
        let sz = self.layout.icon_size;
        let k = self.scale;
        let px_sz = (sz * k).round().max(1.0) as u32;
        let off = self.gfx.offscreen(px_sz, px_sz, k, |p| {
            paint_slot_icon_only(p, slot, rect(0.0, 0.0, sz, sz), icons, &self.pal);
        });
        let Ok(bgra) = off else {
            return;
        };
        let bmp = Bitmap::new(px_sz, px_sz, bgra);
        if let Ok(h) = Held::new(
            &self.gfx,
            &bmp,
            (px_sz as f32, px_sz as f32),
            (grip_dip.0 * k, grip_dip.1 * k),
            k,
            motion.bounce(),
        ) {
            let _ = self
                .drag_layer
                .Children()
                .and_then(|kids| kids.InsertAtTop(&h.root));
            self.held = Some(h);
        }
    }

    pub fn move_drag_visual(&self, cursor_dip: (f32, f32), vx_dip: f32, motion: Motion) {
        if let Some(ref h) = self.held {
            let _ = h.at(cursor_dip.0 * self.scale, cursor_dip.1 * self.scale);
            let lean = (vx_dip * 0.024).clamp(-13.0, 13.0);
            let _ = h.lean(lean, motion.swing());
        }
    }

    pub fn stop_drag_visual(&mut self, motion: Motion) {
        if let Some(h) = self.held.take() {
            let _ = h.leave(motion.retreat(), Duration::from_millis(120));
            if let Ok(kids) = self.drag_layer.Children() {
                let _ = kids.Remove(&h.root);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_all(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        current_page: usize,
        edit_mode: bool,
        search_query: &str,
        search_focused: bool,
        search_results: &[SearchResult],
        open_folder: Option<(usize, usize)>,
        editing_folder_card: Option<(usize, usize)>,
        folder_editing_title: bool,
        folder_title_draft: &str,
        drawer: Option<&DrawerMode>,
        drawer_scroll: f32,
        catalog: &[AppItem],
        menu: Option<&ContextMenuState>,
        dragging_id: Option<&str>,
        motion: Motion,
    ) {
        self.gc_fx(Instant::now());
        self.recompute_layout(board);
        self.hits.clear();
        self.dim_slider_rect = None;

        let searching = !search_query.trim().is_empty();
        self.sync_chrome(edit_mode, search_query, search_focused, drawer, motion);
        self.sync_pages(
            board,
            icons,
            current_page,
            edit_mode,
            searching,
            editing_folder_card,
            folder_title_draft,
            dragging_id,
            motion,
        );
        self.sync_dots(board, current_page, searching);
        self.sync_dock(board, icons, edit_mode, dragging_id, motion);
        self.sync_search(searching, search_results, &board.background.active, icons);
        self.sync_folder(
            board,
            icons,
            open_folder,
            edit_mode,
            folder_editing_title,
            folder_title_draft,
            dragging_id,
            motion,
        );
        self.sync_drawer(board, icons, drawer, drawer_scroll, catalog, motion);
        self.sync_menu(menu, motion);
    }

    fn sync_chrome(
        &mut self,
        edit_mode: bool,
        search_query: &str,
        search_focused: bool,
        drawer: Option<&DrawerMode>,
        _motion: Motion,
    ) {
        let k = self.scale;
        let l = self.layout.clone();
        let t = l.typo;
        let pal = self.pal;

        // Search pill
        let sp_w = snap_dip(l.search_pill.w, k);
        let sp_h = snap_dip(l.search_pill.h, k);
        let search_icon_sz = (t.bar_text_size * 1.05).clamp(14.0, 20.0);
        let text_left = snap_dip(14.0 + search_icon_sz + 10.0, k);
        self.search_glass
            .place(l.search_pill, l.search_pill.h * 0.5, k, None);
        let sp = px(l.search_pill, k);
        let _ = self.search_layer.visual.SetOffset(Vector3 {
            X: sp.x,
            Y: sp.y,
            Z: 0.0,
        });
        let mut sh = Hasher64::new();
        sh.mix_str(search_query);
        sh.mix_f32(sp_w);
        sh.mix_f32(sp_h);
        sh.mix_f32(k);
        sh.mix_f32(t.text_scale);
        sh.mix_bool(pal.dark);
        sh.mix_color(pal.text);
        sh.mix_color(pal.dim);
        let sig = sh.finish();
        if self.search_sig != sig || self.search_layer.stale() {
            self.search_sig = sig;
            let _ = self.search_layer.paint(sp_w, sp_h, k, |p| {
                p.icon(
                    '\u{E721}',
                    rect(
                        snap_dip(12.0, k),
                        0.0,
                        snap_dip(search_icon_sz + 8.0, k),
                        sp_h,
                    ),
                    search_icon_sz,
                    pal.dim,
                );
                let txt_rect = rect(text_left, 0.0, (sp_w - text_left - 38.0).max(20.0), sp_h);
                if search_query.is_empty() {
                    p.text(
                        "Search apps...  (Type anywhere)",
                        txt_rect,
                        TextStyle {
                            size: t.bar_text_size,
                            weight: 400,
                            align: Align::Left,
                            color: pal.dim,
                            wrap: false,
                        },
                    );
                } else {
                    p.text(
                        search_query,
                        txt_rect,
                        TextStyle {
                            size: t.bar_text_size,
                            weight: 500,
                            align: Align::Left,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    let clr = rect(
                        snap_dip(sp_w - 34.0, k),
                        snap_dip((sp_h - 24.0) * 0.5, k),
                        24.0,
                        24.0,
                    );
                    p.circle(clr.cx(), clr.cy(), 10.5, pal.track);
                    p.icon('\u{E711}', clr, 9.5, pal.dim);
                }
            });
        }
        self.hits.push(HitZone {
            rect: l.search_pill,
            action: HitAction::FocusSearch,
        });
        if !search_query.is_empty() {
            let clr = rect(
                l.search_pill.right() - 36.0,
                l.search_pill.y + 4.0,
                32.0,
                l.search_pill.h - 8.0,
            );
            self.hits.push(HitZone {
                rect: clr,
                action: HitAction::ClearSearch,
            });
        }
        if search_focused && drawer.is_none() {
            let tw = self
                .gfx
                .shared
                .measure(search_query, t.bar_text_size, 500, None)
                .0;
            let cx = (l.search_pill.x + text_left + tw + 1.0).min(l.search_pill.right() - 38.0);
            let ch = (t.bar_text_size * 1.45)
                .min(l.search_pill.h - 14.0)
                .max(14.0);
            let cy = l.search_pill.cy() - ch * 0.5;
            let _ = self.search_caret.visual.SetIsVisible(true);
            let _ = self
                .search_caret
                .place(rect(cx * k, cy * k, 2.0 * k, ch * k));
        } else {
            let _ = self.search_caret.visual.SetIsVisible(false);
        }

        let btn_icon_sz = (t.bar_btn_text_size * 1.04).clamp(13.0, 18.0);
        let solo_icon_sz = (l.top_bar.h * 0.36).clamp(15.0, 20.0);

        let paint_pill = |glass: &mut TrackedGlass,
                          layer: &Layer,
                          cached_sig: &mut u64,
                          r_dip: Rect,
                          active: bool,
                          glyph: char,
                          label: &str| {
            let rw = snap_dip(r_dip.w, k);
            let rh = snap_dip(r_dip.h, k);
            glass.place(r_dip, r_dip.h * 0.5, k, None);
            let rp = px(r_dip, k);
            let _ = layer.visual.SetOffset(Vector3 {
                X: rp.x,
                Y: rp.y,
                Z: 0.0,
            });
            let mut h = Hasher64::new();
            h.mix_bool(active);
            h.mix_u64(glyph as u64);
            h.mix_str(label);
            h.mix_f32(rw);
            h.mix_f32(rh);
            h.mix_f32(k);
            h.mix_f32(t.text_scale);
            h.mix_bool(pal.dark);
            h.mix_color(pal.accent);
            h.mix_color(pal.text);
            let s = h.finish();
            if *cached_sig != s || layer.stale() {
                *cached_sig = s;
                let _ = layer.paint(rw, rh, k, |p| {
                    if active {
                        p.fill(
                            p.area().inset(3.0, 3.0),
                            (rh - 6.0) * 0.5,
                            pal.accent.alpha(0.38),
                        );
                    }
                    let col = if active {
                        pal.text
                    } else {
                        pal.text.alpha(0.94)
                    };
                    if label.is_empty() {
                        p.icon(glyph, p.area(), solo_icon_sz, col);
                    } else {
                        let gx = snap_dip(11.0, k);
                        let gw = snap_dip(btn_icon_sz + 5.0, k);
                        let tx = snap_dip(gx + gw + 2.0, k);
                        p.icon(glyph, rect(gx, 0.0, gw, rh), btn_icon_sz, col);
                        p.text(
                            label,
                            rect(tx, 0.0, (rw - tx - 6.0).max(16.0), rh),
                            TextStyle {
                                size: t.bar_btn_text_size,
                                weight: 600,
                                align: Align::Left,
                                color: col,
                                wrap: false,
                            },
                        );
                    }
                });
            }
        };

        paint_pill(
            &mut self.edit_glass,
            &self.edit_layer,
            &mut self.edit_sig,
            l.edit_btn,
            edit_mode,
            if edit_mode { '\u{E73E}' } else { '\u{E70F}' },
            if edit_mode { "Done" } else { "Edit" },
        );
        self.hits.push(HitZone {
            rect: l.edit_btn,
            action: HitAction::ToggleEdit,
        });

        let add_on = matches!(drawer, Some(DrawerMode::AddApp { .. }));
        paint_pill(
            &mut self.add_glass,
            &self.add_layer,
            &mut self.add_sig,
            l.add_btn,
            add_on,
            '\u{E710}',
            "Add",
        );
        self.hits.push(HitZone {
            rect: l.add_btn,
            action: HitAction::OpenAddDrawer,
        });

        let bg_on = matches!(drawer, Some(DrawerMode::BackgroundStudio));
        paint_pill(
            &mut self.bg_glass,
            &self.bg_layer,
            &mut self.bg_sig,
            l.bg_btn,
            bg_on,
            '\u{E790}',
            "",
        );
        self.hits.push(HitZone {
            rect: l.bg_btn,
            action: HitAction::OpenBgDrawer,
        });

        let set_on = matches!(drawer, Some(DrawerMode::Settings));
        paint_pill(
            &mut self.settings_glass,
            &self.settings_layer,
            &mut self.settings_sig,
            l.settings_btn,
            set_on,
            '\u{E713}',
            "",
        );
        self.hits.push(HitZone {
            rect: l.settings_btn,
            action: HitAction::OpenSettingsDrawer,
        });

        if l.show_close_btn {
            paint_pill(
                &mut self.close_glass,
                &self.close_layer,
                &mut self.close_sig,
                l.close_btn,
                false,
                '\u{E711}',
                "",
            );
            self.hits.push(HitZone {
                rect: l.close_btn,
                action: HitAction::CloseOverlay,
            });
        } else {
            self.close_glass.hide();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_pages(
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
        let wall_tone = LabelTone::for_wallpaper(&board.background.active, pal.dark);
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
                        let id = folder.id.clone();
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
                        card_vis.set_jiggle(edit_mode && !is_dragged, p.slot_idx + pi * 17);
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
                            let cid = item.id.clone();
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
                                edit_mode && !child_dragged,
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
                                    None,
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
                                    Some(card_tone.secondary_text_color()),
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
                        let id = slot.id().to_string();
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
                        entry.set_jiggle(edit_mode && !is_dragged, p.slot_idx + pi * 17, false);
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
                            None,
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

    fn sync_dots(&mut self, board: &Board, current_page: usize, hidden: bool) {
        if hidden || board.pages.len() <= 1 {
            self.dots_glass.hide();
            return;
        }
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;
        let count = board.pages.len();
        let dw = snap_dip(l.dots_pill.w, k);
        let dh = snap_dip(l.dots_pill.h, k);
        self.dots_glass
            .place(l.dots_pill, l.dots_pill.h * 0.5, k, None);
        let dp = px(l.dots_pill, k);
        let _ = self.dots_layer.visual.SetOffset(Vector3 {
            X: dp.x,
            Y: dp.y,
            Z: 0.0,
        });

        let mut h = Hasher64::new();
        h.mix_u64(count as u64);
        h.mix_u64(current_page as u64);
        h.mix_f32(dw);
        h.mix_f32(dh);
        h.mix_f32(k);
        h.mix_bool(pal.dark);
        h.mix_color(pal.text);
        let sig = h.finish();
        if self.dots_sig != sig || self.dots_layer.stale() {
            self.dots_sig = sig;
            let _ = self.dots_layer.paint(dw, dh, k, |p| {
                let pitch = 16.0;
                let start = (dw - count as f32 * pitch) * 0.5;
                for i in 0..count {
                    let cx = start + i as f32 * pitch + pitch * 0.5;
                    let cy = dh * 0.5;
                    let active = i == current_page;
                    p.circle(
                        cx,
                        cy,
                        if active { 4.0 } else { 3.0 },
                        if active { pal.text } else { pal.faint },
                    );
                }
            });
        }
        for i in 0..count {
            self.hits.push(HitZone {
                rect: l.dot_rect(i),
                action: HitAction::SelectPage(i),
            });
        }
    }

    fn sync_dock(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        edit_mode: bool,
        dragging_id: Option<&str>,
        motion: Motion,
    ) {
        let l = self.layout.clone();
        if !l.show_dock {
            self.dock_glass.hide();
            let _ = self.dock_tiles_root.SetIsVisible(false);
            return;
        }
        let _ = self.dock_tiles_root.SetIsVisible(true);

        let k = self.scale;
        let pal = self.pal;
        self.dock_glass.place(l.dock_pill, 24.0, k, motion.panel());

        let mut alive = HashSet::new();
        for (i, item) in board.dock.iter().enumerate() {
            let id = item.id.clone();
            alive.insert(id.clone());
            let r = l.dock_slot_rect(i);
            let is_dragged = dragging_id == Some(id.as_str());
            let icon_r = rect(0.0, 0.0, r.w, r.h);

            let entry = if let Some(tv) = self.dock_tiles.get_mut(&id) {
                tv
            } else {
                let Ok(tv) = TileVisual::new(&self.gfx, &self.text_engine, r.w, r.h, icon_r, k)
                else {
                    continue;
                };
                let _ = self
                    .dock_tiles_root
                    .Children()
                    .and_then(|kids| kids.InsertAtTop(&tv.outer));
                self.dock_tiles.insert(id.clone(), tv);
                self.dock_tiles.get_mut(&id).unwrap()
            };

            entry.resize(r.w, r.h, icon_r, k);
            entry.set_pos(r.x * k, r.y * k, motion.follow());
            entry.set_jiggle(edit_mode && !is_dragged, i + 101, false);
            entry.hide_label();
            let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

            let mut th = Hasher64::new();
            th.mix_u64(icons.icon_version(item));
            th.mix_bool(edit_mode);
            th.mix_bool(is_dragged);
            th.mix_bool(pal.dark);
            th.mix_f32(r.w);
            th.mix_f32(r.h);
            th.mix_f32(k);
            let tsig = th.finish();
            if entry.icon_sig != tsig || entry.icon_layer.stale() {
                entry.icon_sig = tsig;
                let slot = Slot::App(item.clone());
                let pad = entry.holder_pad_dip;
                let (hw, hh) = entry.holder_size_dip;
                let iw = snap_dip(r.w, k);
                let ih = snap_dip(r.h, k);
                let _ = entry.icon_layer.paint(hw, hh, k, |p| {
                    paint_slot_icon_only(p, &slot, rect(pad, pad, iw, ih), icons, &pal);
                    if edit_mode && !is_dragged {
                        paint_delete_badge(p, pad + 1.0, pad + 1.0, pal.bad);
                    }
                });
            }
        }

        let dead: Vec<String> = self
            .dock_tiles
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(tv) = self.dock_tiles.remove(&id) {
                let _ = self
                    .dock_tiles_root
                    .Children()
                    .and_then(|kids| kids.Remove(&tv.outer));
            }
        }
    }

    fn sync_search(
        &mut self,
        searching: bool,
        results: &[SearchResult],
        bg_kind: &BackgroundKind,
        icons: &mut IconStore,
    ) {
        let _ = self.search_root.SetIsVisible(searching);
        if !searching {
            return;
        }
        let k = self.scale;
        let l = self.layout.clone();
        let t = l.typo;
        let pal = self.pal;
        let wall_tone = LabelTone::for_wallpaper(bg_kind, pal.dark);

        let mut h = Hasher64::new();
        for r in results.iter().take(24) {
            h.mix_str(&r.item.id);
            h.mix_str(&r.item.name);
            if let Some(ref f) = r.folder_name {
                h.mix_str(f);
            }
            h.mix_u64(icons.icon_version(&r.item));
        }
        h.mix_f32(k);
        h.mix_f32(t.text_scale);
        h.mix_bool(pal.dark);
        h.mix_color(pal.text);
        h.mix_u64(tone_code(wall_tone));
        h.mix_f32(l.search_grid_bounds.w);
        h.mix_f32(l.search_grid_bounds.h);
        h.mix_f32(l.icon_size);
        let sig = h.finish();
        if self.search_results_sig == sig {
            return;
        }
        self.search_results_sig = sig;

        for (_, tv) in self.search_tiles.drain(..) {
            let _ = self
                .search_root
                .Children()
                .and_then(|kids| kids.Remove(&tv.outer));
        }

        let icon_sz = snap_dip(l.icon_size, k);
        let sub_line_h = (t.sub_label_size * 1.35).ceil();

        for (i, res) in results.iter().take(24).enumerate() {
            let tr = l.search_tile_rect(i);
            let ir = rect(
                snap_dip((tr.w - icon_sz) * 0.5, k),
                snap_dip(6.0, k),
                icon_sz,
                icon_sz,
            );
            let Ok(mut tv) = TileVisual::new(&self.gfx, &self.text_engine, tr.w, tr.h, ir, k)
            else {
                continue;
            };
            let _ = put(&tv.outer, h!("Offset.X"), (tr.x * k).round());
            let _ = put(&tv.outer, h!("Offset.Y"), (tr.y * k).round());

            let slot = Slot::App(res.item.clone());
            let pad = tv.holder_pad_dip;
            let (hw, hh) = tv.holder_size_dip;
            let _ = tv.icon_layer.paint(hw, hh, k, |p| {
                paint_slot_icon_only(p, &slot, rect(pad, pad, icon_sz, icon_sz), icons, &pal);
            });

            let ly = snap_dip(ir.bottom() + 5.0, k);
            let lw = snap_dip((tr.w - 4.0).max(16.0), k);
            let lh = snap_dip((tr.h - ly).max(t.tile_label_line_h), k);
            let spec = TwoPartLabelSpec {
                primary: &res.item.name,
                primary_size: t.tile_label_size,
                primary_line_h: t.tile_label_line_h,
                secondary: res.folder_name.as_deref(),
                secondary_size: t.sub_label_size,
                secondary_line_h: sub_line_h,
                weight: 600,
                tone: wall_tone,
                primary_color: None,
                secondary_color: None,
                pill_boost: false,
            };
            let _ = tv.label_surface.paint_two_part_label(lw, lh, k, &spec);
            tv.label_surface.place(snap_dip(2.0, k), ly, k);
            tv.label_sig = 1;

            let _ = self
                .search_root
                .Children()
                .and_then(|kids| kids.InsertAtTop(&tv.outer));
            self.search_tiles.push((res.item.id.clone(), tv));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_folder(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        open_folder: Option<(usize, usize)>,
        edit_mode: bool,
        editing_title: bool,
        title_draft: &str,
        dragging_id: Option<&str>,
        motion: Motion,
    ) {
        let Some((fp, fs)) = open_folder else {
            if self.folder_open {
                self.folder_open = false;
                let _ = fade(
                    &self.folder_dim,
                    None,
                    0.0,
                    Duration::from_millis(130),
                    Duration::ZERO,
                );
                let _ = self.folder_dim.SetIsVisible(false);
                self.folder_glass.pop_out(Duration::from_millis(120));
                let _ = self.folder_caret.visual.SetIsVisible(false);
            }
            for (_, tv) in self.folder_tiles.drain() {
                let _ = self
                    .folder_tiles_root
                    .Children()
                    .and_then(|kids| kids.Remove(&tv.outer));
            }
            return;
        };
        let Some(Slot::Folder(folder)) = board.pages.get(fp).and_then(|p| p.slots.get(fs)) else {
            return;
        };
        let k = self.scale;
        let l = self.layout.clone();
        let t = l.typo;
        let pal = self.pal;
        let card_tone = LabelTone::for_card(pal.dark);
        let modal = l.folder_modal_rect(folder.items.len());

        let _ = self.folder_dim.SetIsVisible(true);
        let _ = fade(
            &self.folder_dim,
            None,
            1.0,
            Duration::from_millis(150),
            Duration::ZERO,
        );

        if !self.folder_open {
            self.folder_open = true;
            let placed = pack_page_slots(&board.pages[fp].slots, l.cols, l.rows);
            let src_r = placed
                .iter()
                .find(|p| p.slot_idx == fs)
                .map(|p| l.card_rect(p))
                .unwrap_or_else(|| l.slot_icon_rect(fs));
            self.folder_glass.jump(src_r, 22.0, k);
            self.folder_glass.place(modal, 28.0, k, motion.panel());
        } else {
            self.folder_glass.place(modal, 28.0, k, motion.panel());
        }

        let title_r = l.folder_title_rect(modal);
        let tw_dip = snap_dip(title_r.w, k);
        let th_dip = snap_dip(title_r.h, k);
        let tp = px(title_r, k);
        let _ = self.folder_header.visual.SetOffset(Vector3 {
            X: tp.x,
            Y: tp.y,
            Z: 0.0,
        });
        let shown_title = if editing_title {
            title_draft
        } else {
            &folder.name
        };
        let mut hh = Hasher64::new();
        hh.mix_str(shown_title);
        hh.mix_bool(editing_title);
        hh.mix_f32(tw_dip);
        hh.mix_f32(th_dip);
        hh.mix_f32(k);
        hh.mix_f32(t.text_scale);
        hh.mix_bool(pal.dark);
        hh.mix_color(pal.text);
        let hsig = hh.finish();
        if self.folder_header_sig != hsig || self.folder_header.stale() {
            self.folder_header_sig = hsig;
            let _ = self.folder_header.paint(tw_dip, th_dip, k, |p| {
                if editing_title {
                    p.fill(p.area().inset(24.0, 2.0), 12.0, pal.well);
                    p.stroke(p.area().inset(24.0, 2.0), 12.0, 1.2, pal.accent.alpha(0.75));
                }
                p.text(
                    shown_title,
                    p.area(),
                    TextStyle {
                        size: t.modal_title_size,
                        weight: 600,
                        align: Align::Center,
                        color: pal.text,
                        wrap: false,
                    },
                );
            });
        }
        self.hits.push(HitZone {
            rect: title_r,
            action: HitAction::FolderTitleEdit,
        });
        if editing_title {
            let tw = self
                .gfx
                .shared
                .measure(title_draft, t.modal_title_size, 600, None)
                .0;
            let cx = title_r.cx() + tw * 0.5 + 2.0;
            let ch = (t.modal_title_size * 1.30).min(title_r.h - 10.0).max(16.0);
            let cy = title_r.cy() - ch * 0.5;
            let _ = self.folder_caret.visual.SetIsVisible(true);
            let _ = self
                .folder_caret
                .place(rect(cx * k, cy * k, 2.0 * k, ch * k));
        } else {
            let _ = self.folder_caret.visual.SetIsVisible(false);
        }

        let mut alive = HashSet::new();
        let count = folder.items.len();
        let icon_sz = snap_dip(l.icon_size, k);
        for (i, item) in folder.items.iter().enumerate() {
            let id = item.id.clone();
            alive.insert(id.clone());
            let r = l.folder_item_rect(modal, i, count);
            let ir = rect(
                snap_dip((r.w - icon_sz) * 0.5, k),
                snap_dip(6.0, k),
                icon_sz,
                icon_sz,
            );
            let is_dragged = dragging_id == Some(id.as_str());

            let entry = if let Some(tv) = self.folder_tiles.get_mut(&id) {
                tv
            } else {
                let Ok(tv) = TileVisual::new(&self.gfx, &self.text_engine, r.w, r.h, ir, k) else {
                    continue;
                };
                let _ = self
                    .folder_tiles_root
                    .Children()
                    .and_then(|kids| kids.InsertAtTop(&tv.outer));
                self.folder_tiles.insert(id.clone(), tv);
                self.folder_tiles.get_mut(&id).unwrap()
            };
            entry.resize(r.w, r.h, ir, k);
            entry.set_pos(r.x * k, r.y * k, motion.follow());
            entry.set_jiggle(edit_mode && !is_dragged, i + 203, false);
            let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

            let mut ih = Hasher64::new();
            ih.mix_u64(icons.icon_version(item));
            ih.mix_bool(edit_mode);
            ih.mix_bool(is_dragged);
            ih.mix_bool(pal.dark);
            ih.mix_f32(icon_sz);
            ih.mix_f32(k);
            let isig = ih.finish();
            if entry.icon_sig != isig || entry.icon_layer.stale() {
                entry.icon_sig = isig;
                let slot = Slot::App(item.clone());
                let pad = entry.holder_pad_dip;
                let (hw, hh) = entry.holder_size_dip;
                let _ = entry.icon_layer.paint(hw, hh, k, |p| {
                    let local_ir = rect(pad, pad, icon_sz, icon_sz);
                    paint_slot_icon_only(p, &slot, local_ir, icons, &pal);
                    if edit_mode && !is_dragged {
                        paint_delete_badge(p, pad + 1.0, pad + 1.0, pal.bad);
                    }
                });
            }

            let ly = snap_dip(ir.bottom() + 5.0, k);
            let lh = (r.h - ly).max(t.tile_label_line_h);
            entry.sync_label(
                2.0,
                ly,
                (r.w - 4.0).max(16.0),
                lh,
                &item.name,
                t.tile_label_size,
                t.tile_label_line_h,
                600,
                l.tile_max_lines,
                card_tone,
                None,
            );
        }

        let dead: Vec<String> = self
            .folder_tiles
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(tv) = self.folder_tiles.remove(&id) {
                let _ = self
                    .folder_tiles_root
                    .Children()
                    .and_then(|kids| kids.Remove(&tv.outer));
            }
        }
    }

    fn sync_drawer(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        drawer: Option<&DrawerMode>,
        drawer_scroll: f32,
        catalog: &[AppItem],
        motion: Motion,
    ) {
        let Some(mode) = drawer else {
            if self.drawer_open {
                self.drawer_open = false;
                self.drawer_glass.pop_out(Duration::from_millis(130));
                let _ = self.drawer_caret.visual.SetIsVisible(false);
            }
            self.drawer_hits_cache.clear();
            self.drawer_slider_cache = None;
            self.drawer_max_scroll = 0.0;
            return;
        };

        let k = self.scale;
        let l = self.layout.clone();
        let dm = l.drawer_metrics();
        let t = l.typo;
        let pal = self.pal;
        let dr = l.drawer_rect;
        let dr_w = snap_dip(dr.w, k);
        let dr_h = snap_dip(dr.h, k);

        if !self.drawer_open {
            self.drawer_open = true;
            let start = rect(l.screen_w + 24.0, dr.y, dr.w, dr.h);
            self.drawer_glass.jump(start, 24.0, k);
            self.drawer_glass.place(dr, 24.0, k, motion.panel());
        } else {
            self.drawer_glass.place(dr, 24.0, k, motion.panel());
        }

        let dp = px(dr, k);
        let _ = self.drawer_layer.visual.SetOffset(Vector3 {
            X: dp.x,
            Y: dp.y,
            Z: 0.0,
        });
        let startup = crate::win_util::startup_enabled();
        let bg_err = self.bg.last_error.clone();

        let mut dh = Hasher64::new();
        dh.mix_f32(dr_w);
        dh.mix_f32(dr_h);
        dh.mix_f32(k);
        dh.mix_f32(t.text_scale);
        dh.mix_f32(l.bottom_inset);
        dh.mix_bool(l.show_dock);
        dh.mix_f32(drawer_scroll);
        dh.mix_bool(pal.dark);
        dh.mix_color(pal.accent);
        dh.mix_color(pal.text);
        dh.mix_bool(startup);
        if let Some(ref e) = bg_err {
            dh.mix_str(e);
        }
        match mode {
            DrawerMode::BackgroundStudio => {
                dh.mix_u64(1);
                dh.mix_str(board.background.active.label());
                dh.mix_str(board.background.active.custom_id().unwrap_or(""));
                dh.mix_f32(board.background.dim_opacity);
                dh.mix_bool(board.background.parallax);
                dh.mix_u64(board.settings.bg_quality as u64);
                dh.mix_u64(board.custom_backgrounds.len() as u64);
                for cb in &board.custom_backgrounds {
                    dh.mix_str(&cb.id);
                    dh.mix_str(&cb.name);
                }
            }
            DrawerMode::AddApp { scroll, .. } => {
                dh.mix_u64(2);
                dh.mix_u64(*scroll as u64);
                dh.mix_u64(catalog.len() as u64);
                for a in catalog.iter().skip(*scroll).take(16) {
                    dh.mix_u64(icons.icon_version(a));
                }
            }
            DrawerMode::Settings => {
                dh.mix_u64(3);
                dh.mix_u64(board.settings.hotkey.modifiers as u64);
                dh.mix_u64(board.settings.hotkey.vk as u64);
                dh.mix_u64(board.settings.cols as u64);
                dh.mix_u64(board.settings.rows as u64);
                dh.mix_f32(board.settings.ui_scale);
                dh.mix_u64(board.settings.motion_style as u64);
                dh.mix_u64(board.settings.motion_speed as u64);
                dh.mix_u64(board.settings.theme as u64);
                dh.mix_bool(board.settings.close_on_launch);
                dh.mix_bool(board.settings.taskbar_enabled);
                dh.mix_bool(board.settings.taskbar_magnify);
            }
            DrawerMode::EditItem {
                name,
                target_summary,
                icon_path,
                ..
            } => {
                dh.mix_u64(4);
                dh.mix_str(name);
                dh.mix_str(target_summary);
                dh.mix_str(icon_path.as_deref().unwrap_or(""));
            }
        }
        let dsig = dh.finish();

        if self.drawer_sig == dsig && !self.drawer_layer.stale() {
            self.hits.extend(self.drawer_hits_cache.iter().cloned());
            self.dim_slider_rect = self.drawer_slider_cache;
            return;
        }
        self.drawer_sig = dsig;

        let _ = self.drawer_caret.visual.SetIsVisible(false);
        let mut local_hits: Vec<HitZone> = Vec::new();
        let mut local_slider: Option<Rect> = None;
        let mut caret_pos: Option<Rect> = None;
        let mut max_scroll = 0.0f32;

        let _ = self.drawer_layer.paint(dr_w, dr_h, k, |p| {
            let pad = dm.pad;
            let inner_w = dr_w - pad * 2.0;

            let title = match mode {
                DrawerMode::BackgroundStudio => "Background Studio",
                DrawerMode::AddApp { .. } => "Add & Organize",
                DrawerMode::Settings => "SmoothDeck Settings",
                DrawerMode::EditItem { .. } => "Edit Entry",
            };
            let title_h = (dm.body_top - 20.0).max(28.0);
            p.text(
                title,
                rect(pad, 12.0, inner_w - 38.0, title_h),
                TextStyle {
                    size: t.drawer_title_size,
                    weight: 700,
                    align: Align::Left,
                    color: pal.text,
                    wrap: false,
                },
            );
            let close_r = rect(dr_w - pad - 28.0, 12.0 + (title_h - 28.0) * 0.5, 28.0, 28.0);
            p.circle(close_r.cx(), close_r.cy(), 13.0, pal.track);
            p.icon('\u{E711}', close_r, 10.5, pal.text);
            local_hits.push(HitZone {
                rect: close_r.offset(dr.x, dr.y),
                action: HitAction::CloseDrawer,
            });

            let body_top = dm.body_top;
            let body_h = (dr_h - body_top - 12.0).max(120.0);
            let body_rect = rect(0.0, body_top, dr_w, body_h);
            p.clip(body_rect);
            let mut y = body_top - drawer_scroll;

            let push_hit = |hits: &mut Vec<HitZone>, r: Rect, action: HitAction| {
                if r.bottom() >= body_top && r.y <= body_rect.bottom() {
                    let clamped_y = r.y.max(body_top);
                    let clamped_b = r.bottom().min(body_rect.bottom());
                    if clamped_b > clamped_y {
                        hits.push(HitZone {
                            rect: rect(dr.x + r.x, dr.y + clamped_y, r.w, clamped_b - clamped_y),
                            action,
                        });
                    }
                }
            };

            let paint_section = |p: &Painter, y: &mut f32, label: &str| {
                p.text(
                    label,
                    rect(pad, *y, inner_w, dm.section_h),
                    TextStyle {
                        size: t.drawer_section_size,
                        weight: 600,
                        align: Align::Left,
                        color: pal.dim,
                        wrap: false,
                    },
                );
                *y += dm.section_h + 4.0;
            };

            match mode {
                DrawerMode::BackgroundStudio => {
                    if let Some(ref err) = bg_err {
                        let eh =
                            (p.height(err, t.drawer_row_sub_size, 500, (inner_w - 20.0).max(80.0))
                                + 16.0)
                                .max(44.0);
                        let br = rect(pad, y, inner_w, eh);
                        p.fill(br, 10.0, pal.bad.alpha(0.20));
                        p.stroke(br, 10.0, 1.0, pal.bad.alpha(0.55));
                        p.text(
                            err,
                            br.inset(10.0, 6.0),
                            TextStyle {
                                size: t.drawer_row_sub_size,
                                weight: 500,
                                align: Align::Left,
                                color: pal.text,
                                wrap: true,
                            },
                        );
                        y += eh + 8.0;
                    }

                    let glass_on = matches!(board.background.active, BackgroundKind::FrostedGlass);
                    let gr = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        gr,
                        "Transparent Glass",
                        "Airy frosted desktop sheen",
                        glass_on,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(
                        &mut local_hits,
                        gr,
                        HitAction::SelectBg(BackgroundKind::FrostedGlass),
                    );
                    y += dm.option_row_h + 6.0;

                    let live_on =
                        matches!(board.background.active, BackgroundKind::LiveDesktopBlur);
                    let lr = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        lr,
                        "Deep Desktop Blur",
                        "Richer Windows 11 Acrylic veil",
                        live_on,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(
                        &mut local_hits,
                        lr,
                        HitAction::SelectBg(BackgroundKind::LiveDesktopBlur),
                    );
                    y += dm.option_row_h + 10.0;

                    paint_section(p, &mut y, "Built-in Shader & 3D Scenes");
                    for preset in BuiltinPreset::ALL {
                        let on = matches!(
                            board.background.active,
                            BackgroundKind::BuiltinShader(x) if x == preset
                        );
                        let pr = rect(pad, y, inner_w, dm.option_row_h);
                        paint_option_row(
                            p,
                            pr,
                            preset.label(),
                            preset.subtitle(),
                            on,
                            &pal,
                            &t,
                            &dm,
                        );
                        push_hit(
                            &mut local_hits,
                            pr,
                            HitAction::SelectBg(BackgroundKind::BuiltinShader(preset)),
                        );
                        y += dm.option_row_h + 6.0;
                    }

                    y += 4.0;
                    paint_section(p, &mut y, "Render Quality");
                    let qw = (inner_w - 12.0) / 3.0;
                    for (i, q) in BgQuality::ALL.iter().enumerate() {
                        let on = board.settings.bg_quality == *q;
                        let qr = rect(pad + i as f32 * (qw + 6.0), y, qw, dm.chip_h);
                        p.fill(qr, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            q.label(),
                            qr,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, qr, HitAction::SetBgQuality(*q));
                    }
                    y += dm.chip_h + 10.0;

                    paint_section(p, &mut y, "Dim Scrim & Parallax");
                    let par_w = (82.0 * t.text_scale.sqrt()).round().clamp(82.0, 128.0);
                    let slider_r = rect(pad, y, (inner_w - par_w - 10.0).max(80.0), dm.chip_h);
                    let track_r = rect(slider_r.x, slider_r.cy() - 3.0, slider_r.w, 6.0);
                    p.fill(track_r, 3.0, pal.track);
                    let frac = (board.background.dim_opacity / 0.78).clamp(0.0, 1.0);
                    p.fill(
                        rect(track_r.x, track_r.y, track_r.w * frac, 6.0),
                        3.0,
                        pal.accent,
                    );
                    p.circle(track_r.x + track_r.w * frac, track_r.cy(), 8.0, pal.text);
                    if slider_r.bottom() >= body_top && slider_r.y <= body_rect.bottom() {
                        local_slider = Some(slider_r.offset(dr.x, dr.y));
                    }

                    let par_r = rect(slider_r.right() + 10.0, y, par_w, dm.chip_h);
                    p.fill(
                        par_r,
                        dm.chip_h * 0.5,
                        if board.background.parallax {
                            pal.accent.alpha(0.35)
                        } else {
                            pal.track
                        },
                    );
                    p.text(
                        if board.background.parallax {
                            "Parallax"
                        } else {
                            "Static"
                        },
                        par_r,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, par_r, HitAction::ToggleParallax);
                    y += dm.chip_h + 12.0;

                    paint_section(p, &mut y, "Upload Custom Background");
                    let bw = (inner_w - 8.0) * 0.5;
                    for (idx, (kind, label)) in [
                        (CustomBgType::Image, "+ Image"),
                        (CustomBgType::Video, "+ Video"),
                        (CustomBgType::Model3D, "+ 3D (.obj)"),
                        (CustomBgType::Shader, "+ Shader"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let bx = pad + (idx % 2) as f32 * (bw + 8.0);
                        let by = y + (idx / 2) as f32 * (dm.btn_h + 6.0);
                        let r = rect(bx, by, bw, dm.btn_h);
                        p.fill(r, 10.0, pal.card);
                        p.stroke(r, 10.0, 1.0, pal.line);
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
                        push_hit(&mut local_hits, r, HitAction::UploadBg(*kind));
                    }
                    y += (dm.btn_h + 6.0) * 2.0 + 8.0;

                    if !board.custom_backgrounds.is_empty() {
                        paint_section(p, &mut y, "Your Backgrounds");
                        for cb in &board.custom_backgrounds {
                            let on = board.background.active.custom_id() == Some(cb.id.as_str());
                            let row = rect(pad, y, inner_w - 34.0, dm.option_row_h);
                            paint_option_row(p, row, &cb.name, cb.kind.label(), on, &pal, &t, &dm);
                            push_hit(
                                &mut local_hits,
                                row,
                                HitAction::SelectBg(cb.to_background_kind()),
                            );
                            let del_r = rect(
                                row.right() + 6.0,
                                y + (dm.option_row_h - 26.0) * 0.5,
                                26.0,
                                26.0,
                            );
                            p.circle(del_r.cx(), del_r.cy(), 12.0, pal.bad.alpha(0.25));
                            p.icon('\u{E711}', del_r, 9.5, pal.bad);
                            push_hit(
                                &mut local_hits,
                                del_r,
                                HitAction::DeleteCustomBg(cb.id.clone()),
                            );
                            y += dm.option_row_h + 6.0;
                        }
                    }
                }

                DrawerMode::AddApp { scroll, .. } => {
                    let bw = (inner_w - 8.0) * 0.5;
                    let r1 = rect(pad, y, bw, dm.btn_h);
                    p.fill(r1, 10.0, pal.accent.alpha(0.32));
                    p.text(
                        "+ New Folder",
                        r1,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, r1, HitAction::NewFolderCard);

                    let r2 = rect(r1.right() + 8.0, y, bw, dm.btn_h);
                    p.fill(r2, 10.0, pal.card);
                    p.stroke(r2, 10.0, 1.0, pal.line);
                    p.text(
                        "Smart Group",
                        r2,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, r2, HitAction::SmartGroupFolders);
                    y += dm.btn_h + 6.0;

                    let r3 = rect(pad, y, bw, dm.btn_h);
                    p.fill(r3, 10.0, pal.card);
                    p.stroke(r3, 10.0, 1.0, pal.line);
                    p.text(
                        "+ Exe / File",
                        r3,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, r3, HitAction::AddCustomFile);

                    let r4 = rect(r3.right() + 8.0, y, bw, dm.btn_h);
                    p.fill(r4, 10.0, pal.card);
                    p.stroke(r4, 10.0, 1.0, pal.line);
                    p.text(
                        "+ New Page",
                        r4,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, r4, HitAction::NewEmptyPage);
                    y += dm.btn_h + 10.0;

                    p.text(
                        &format!("Installed Windows Apps ({})", catalog.len()),
                        rect(pad, y, inner_w - 64.0, dm.section_h),
                        TextStyle {
                            size: t.drawer_section_size,
                            weight: 600,
                            align: Align::Left,
                            color: pal.dim,
                            wrap: false,
                        },
                    );
                    let up_r = rect(
                        dr_w - pad - 56.0,
                        y + (dm.section_h - 22.0) * 0.5,
                        24.0,
                        22.0,
                    );
                    let dn_r = rect(
                        dr_w - pad - 26.0,
                        y + (dm.section_h - 22.0) * 0.5,
                        24.0,
                        22.0,
                    );
                    p.fill(up_r, 6.0, pal.track);
                    p.fill(dn_r, 6.0, pal.track);
                    p.icon('\u{E70E}', up_r, 10.0, pal.text);
                    p.icon('\u{E70D}', dn_r, 10.0, pal.text);
                    push_hit(&mut local_hits, up_r, HitAction::ScrollAddList(-6));
                    push_hit(&mut local_hits, dn_r, HitAction::ScrollAddList(6));
                    y += dm.section_h + 6.0;

                    let row_h = dm.catalog_row_h;
                    let icon_sq = (row_h - 12.0).clamp(28.0, 36.0);
                    let max_rows =
                        ((body_rect.bottom() - y) / (row_h + 4.0)).floor().max(1.0) as usize;
                    for (offset, app) in catalog.iter().skip(*scroll).take(max_rows).enumerate() {
                        let cat_idx = *scroll + offset;
                        let row = rect(pad, y, inner_w, row_h);
                        p.fill(row, 10.0, pal.card);
                        let slot = Slot::App(app.clone());
                        paint_slot_icon_only(
                            p,
                            &slot,
                            rect(
                                row.x + 8.0,
                                row.y + (row_h - icon_sq) * 0.5,
                                icon_sq,
                                icon_sq,
                            ),
                            icons,
                            &pal,
                        );
                        let text_x = row.x + 16.0 + icon_sq;
                        p.text(
                            &app.name,
                            rect(
                                text_x,
                                row.y,
                                (row.right() - text_x - 34.0).max(40.0),
                                row.h,
                            ),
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
                            rect(row.right() - 32.0, row.y, 24.0, row.h),
                            12.0,
                            pal.accent,
                        );
                        push_hit(&mut local_hits, row, HitAction::AddCatalogApp(cat_idx));
                        y += row_h + 4.0;
                    }
                }

                DrawerMode::Settings => {
                    paint_section(p, &mut y, "Global Hotkey");
                    let bw = (inner_w - 8.0) * 0.5;
                    let presets = HotkeySpec::presets();
                    for (i, hk) in presets.iter().enumerate() {
                        let on = board.settings.hotkey == *hk;
                        let r = rect(
                            pad + (i % 2) as f32 * (bw + 8.0),
                            y + (i / 2) as f32 * (dm.chip_h + 6.0),
                            bw,
                            dm.chip_h,
                        );
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            &format_hotkey(*hk),
                            r,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, r, HitAction::SetHotkey(*hk));
                    }
                    let hk_rows = presets.len().div_ceil(2) as f32;
                    y += hk_rows * (dm.chip_h + 6.0) + 6.0;

                    paint_section(p, &mut y, "Grid Density (Cols × Rows)");
                    let grids = [(6usize, 4usize), (8, 4), (8, 5), (10, 5), (10, 6)];
                    if dm.wrap_grid_presets {
                        // 3 + 2 wrapped layout at >= 160% Windows Text Size so labels never clip.
                        let gw3 = (inner_w - 12.0) / 3.0;
                        let gw2 = (inner_w - 6.0) * 0.5;
                        for (i, (c, r)) in grids.iter().enumerate() {
                            let on = board.settings.cols == *c && board.settings.rows == *r;
                            let br = if i < 3 {
                                rect(pad + i as f32 * (gw3 + 6.0), y, gw3, dm.chip_h)
                            } else {
                                rect(
                                    pad + (i - 3) as f32 * (gw2 + 6.0),
                                    y + dm.chip_h + 6.0,
                                    gw2,
                                    dm.chip_h,
                                )
                            };
                            p.fill(br, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                            p.text(
                                &format!("{c}×{r}"),
                                br,
                                TextStyle {
                                    size: t.drawer_btn_size,
                                    weight: 600,
                                    align: Align::Center,
                                    color: pal.text,
                                    wrap: false,
                                },
                            );
                            push_hit(&mut local_hits, br, HitAction::SetGrid(*c, *r));
                        }
                        y += (dm.chip_h + 6.0) * 2.0 + 4.0;
                    } else {
                        let gw = (inner_w - 16.0) / 5.0;
                        for (i, (c, r)) in grids.iter().enumerate() {
                            let on = board.settings.cols == *c && board.settings.rows == *r;
                            let br = rect(pad + i as f32 * (gw + 4.0), y, gw, dm.chip_h);
                            p.fill(br, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                            p.text(
                                &format!("{c}×{r}"),
                                br,
                                TextStyle {
                                    size: t.drawer_btn_size,
                                    weight: 600,
                                    align: Align::Center,
                                    color: pal.text,
                                    wrap: false,
                                },
                            );
                            push_hit(&mut local_hits, br, HitAction::SetGrid(*c, *r));
                        }
                        y += dm.chip_h + 10.0;
                    }

                    let ts_pct = (t.text_scale * 100.0).round() as u32;
                    paint_section(
                        p,
                        &mut y,
                        &format!("UI Scale  •  Windows Text Size: {ts_pct}%"),
                    );
                    let scales = [0.85f32, 1.0, 1.15, 1.25];
                    let uw = (inner_w - 18.0) / 4.0;
                    for (i, sc) in scales.iter().enumerate() {
                        let on = (board.settings.ui_scale - *sc).abs() < 0.03;
                        let sr = rect(pad + i as f32 * (uw + 6.0), y, uw, dm.chip_h);
                        p.fill(sr, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            &format!("{}%", (sc * 100.0).round() as u32),
                            sr,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, sr, HitAction::SetUiScale(*sc));
                    }
                    y += dm.chip_h + 10.0;

                    paint_section(p, &mut y, "Animation Style & Speed");
                    let sw = (inner_w - 6.0) * 0.5;
                    for (i, (st, lbl)) in [
                        (MotionStylePref::Springy, "Springy"),
                        (MotionStylePref::Calm, "Calm"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let on = board.settings.motion_style == *st;
                        let r = rect(pad + i as f32 * (sw + 6.0), y, sw, dm.chip_h);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            lbl,
                            r,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, r, HitAction::SetMotionStyle(*st));
                    }
                    y += dm.chip_h + 6.0;

                    let spw = (inner_w - 12.0) / 3.0;
                    for (i, (sp, lbl)) in [
                        (MotionSpeedPref::Relaxed, "Relaxed"),
                        (MotionSpeedPref::Normal, "Normal"),
                        (MotionSpeedPref::Snappy, "Snappy"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let on = board.settings.motion_speed == *sp;
                        let r = rect(pad + i as f32 * (spw + 6.0), y, spw, dm.chip_h);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            lbl,
                            r,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, r, HitAction::SetMotionSpeed(*sp));
                    }
                    y += dm.chip_h + 10.0;

                    paint_section(p, &mut y, "Theme");
                    for (i, (tm, lbl)) in [
                        (ThemeMode::System, "System"),
                        (ThemeMode::Dark, "Dark"),
                        (ThemeMode::Light, "Light"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let on = board.settings.theme == *tm;
                        let r = rect(pad + i as f32 * (spw + 6.0), y, spw, dm.chip_h);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(
                            lbl,
                            r,
                            TextStyle {
                                size: t.drawer_btn_size,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                        push_hit(&mut local_hits, r, HitAction::SetTheme(*tm));
                    }
                    y += dm.chip_h + 10.0;

                    paint_section(p, &mut y, "Desktop & Glass Taskbar");
                    let tb1 = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        tb1,
                        "Glass Taskbar",
                        "Floating frosted taskbar replacing native bar",
                        board.settings.taskbar_enabled,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(&mut local_hits, tb1, HitAction::ToggleTaskbar);
                    y += dm.option_row_h + 6.0;

                    let tb2 = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        tb2,
                        "Taskbar Magnification",
                        "Smooth hover lens zoom on taskbar icons",
                        board.settings.taskbar_magnify,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(&mut local_hits, tb2, HitAction::ToggleTaskbarMagnify);
                    y += dm.option_row_h + 6.0;

                    let t1 = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        t1,
                        "Close Overlay on Launch",
                        "Return to Desktop after starting an app",
                        board.settings.close_on_launch,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(&mut local_hits, t1, HitAction::ToggleCloseOnLaunch);
                    y += dm.option_row_h + 6.0;

                    let t2 = rect(pad, y, inner_w, dm.option_row_h);
                    paint_option_row(
                        p,
                        t2,
                        "Launch at Windows Startup",
                        "Start SmoothDeck automatically at sign-in",
                        startup,
                        &pal,
                        &t,
                        &dm,
                    );
                    push_hit(&mut local_hits, t2, HitAction::ToggleStartup);
                    y += dm.option_row_h + 12.0;

                    let restore_r = rect(pad, y, inner_w, dm.btn_h);
                    p.fill(restore_r, 10.0, pal.warn.alpha(0.20));
                    p.stroke(restore_r, 10.0, 1.0, pal.warn.alpha(0.50));
                    p.text(
                        "Restore Native Desktop & Taskbar",
                        restore_r,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, restore_r, HitAction::RestoreNativeShell);
                    y += dm.btn_h + 10.0;
                }

                DrawerMode::EditItem {
                    name,
                    target_summary,
                    ..
                } => {
                    paint_section(p, &mut y, "Display Name");
                    let field = rect(pad, y, inner_w, dm.input_h);
                    p.fill(field, 10.0, pal.well);
                    p.stroke(field, 10.0, 1.2, pal.accent.alpha(0.8));
                    p.text(
                        name,
                        field.inset(12.0, 0.0),
                        TextStyle {
                            size: t.drawer_input_size,
                            weight: 500,
                            align: Align::Left,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, field, HitAction::FocusItemName);
                    let tw = p.measure(name, t.drawer_input_size, 500);
                    let ch = (t.drawer_input_size * 1.40)
                        .min(dm.input_h - 14.0)
                        .max(16.0);
                    caret_pos = Some(rect(
                        (dr.x + field.x + 12.0 + tw + 1.0).min(dr.x + field.right() - 10.0),
                        dr.y + field.cy() - ch * 0.5,
                        2.0,
                        ch,
                    ));
                    y += dm.input_h + 12.0;

                    paint_section(p, &mut y, "Target");
                    let th = (p.height(
                        target_summary,
                        t.drawer_row_sub_size,
                        400,
                        (inner_w - 20.0).max(80.0),
                    ) + 18.0)
                        .clamp(48.0, 120.0);
                    let tr = rect(pad, y, inner_w, th);
                    p.fill(tr, 10.0, pal.card);
                    p.text(
                        target_summary,
                        tr.inset(10.0, 8.0),
                        TextStyle {
                            size: t.drawer_row_sub_size,
                            weight: 400,
                            align: Align::Left,
                            color: pal.dim,
                            wrap: true,
                        },
                    );
                    y += th + 12.0;

                    let pick_r = rect(pad, y, inner_w, dm.btn_h);
                    p.fill(pick_r, 10.0, pal.card);
                    p.stroke(pick_r, 10.0, 1.0, pal.line);
                    p.text(
                        "Choose Custom Icon (.png / .ico)",
                        pick_r,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, pick_r, HitAction::PickCustomIcon);
                    y += dm.btn_h + 12.0;

                    let bw = (inner_w - 10.0) * 0.5;
                    let save_r = rect(pad, y, bw, dm.btn_h);
                    p.fill(save_r, 10.0, pal.accent);
                    p.text(
                        "Save Changes",
                        save_r,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.on_accent,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, save_r, HitAction::SaveItemEdit);

                    let del_r = rect(save_r.right() + 10.0, y, bw, dm.btn_h);
                    p.fill(del_r, 10.0, pal.bad.alpha(0.28));
                    p.text(
                        "Remove Entry",
                        del_r,
                        TextStyle {
                            size: t.drawer_btn_size,
                            weight: 600,
                            align: Align::Center,
                            color: pal.bad,
                            wrap: false,
                        },
                    );
                    push_hit(&mut local_hits, del_r, HitAction::DeleteEditingItem);
                    y += dm.btn_h + 10.0;
                }
            }

            let content_h = (y + drawer_scroll) - body_top + 12.0;
            max_scroll = (content_h - body_h).max(0.0);
            p.unclip();

            // Subtle scrollbar thumb when drawer overflows vertically
            if max_scroll > 2.0 {
                let thumb_h = ((body_h / content_h) * body_h).clamp(28.0, body_h);
                let frac = (drawer_scroll / max_scroll).clamp(0.0, 1.0);
                let ty = body_top + frac * (body_h - thumb_h);
                p.fill(rect(dr_w - 6.0, ty, 3.5, thumb_h), 2.0, pal.faint);
            }
        });

        self.drawer_max_scroll = max_scroll;
        self.drawer_hits_cache = local_hits.clone();
        self.drawer_slider_cache = local_slider;
        self.hits.extend(local_hits);
        self.dim_slider_rect = local_slider;
        if let Some(cr) = caret_pos {
            let _ = self.drawer_caret.visual.SetIsVisible(true);
            let _ = self.drawer_caret.place(cr.scale(k));
        }
    }

    fn sync_menu(&mut self, menu: Option<&ContextMenuState>, motion: Motion) {
        let Some(m) = menu else {
            self.menu_glass.pop_out(Duration::from_millis(90));
            self.menu_hits_cache.clear();
            self.menu_sig = 0;
            return;
        };
        let k = self.scale;
        let pal = self.pal;
        let dm = self.layout.drawer_metrics();
        let t = self.layout.typo;

        let mut max_lbl_w = 0.0f32;
        for (lbl, _, _) in &m.items {
            let lw = self.gfx.shared.measure(lbl, t.menu_text_size, 500, None).0;
            if lw > max_lbl_w {
                max_lbl_w = lw;
            }
        }
        let w = snap_dip(
            (max_lbl_w + 42.0)
                .ceil()
                .clamp(224.0, (self.layout.screen_w - 24.0).min(420.0)),
            k,
        );
        let row_h = dm.menu_row_h;
        let h = snap_dip(m.items.len() as f32 * row_h + 12.0, k);
        let max_bottom = (self.layout.screen_h - self.layout.bottom_inset - 12.0).max(h + 12.0);
        let x = m
            .origin_dip
            .0
            .min(self.layout.screen_w - w - 12.0)
            .max(12.0);
        let y = m.origin_dip.1.min(max_bottom - h).max(12.0);
        let mr = rect(x, y, w, h);

        let mut mh = Hasher64::new();
        mh.mix_f32(x);
        mh.mix_f32(y);
        mh.mix_f32(w);
        mh.mix_f32(h);
        mh.mix_f32(k);
        mh.mix_f32(t.text_scale);
        mh.mix_bool(pal.dark);
        mh.mix_color(pal.text);
        mh.mix_f32(self.layout.bottom_inset);
        for (lbl, _, d) in &m.items {
            mh.mix_str(lbl);
            mh.mix_bool(*d);
        }
        let msig = mh.finish();
        if self.menu_sig == msig && !self.menu_layer.stale() {
            self.hits.extend(self.menu_hits_cache.iter().cloned());
            return;
        }
        self.menu_sig = msig;

        self.menu_glass.jump(mr, 14.0, k);
        let _ = self
            .menu_glass
            .glass
            .pop_in((m.origin_dip.0 * k, m.origin_dip.1 * k), motion.popover());
        let mp = px(mr, k);
        let _ = self.menu_layer.visual.SetOffset(Vector3 {
            X: mp.x,
            Y: mp.y,
            Z: 0.0,
        });

        let mut local_hits = Vec::new();
        let _ = self.menu_layer.paint(w, h, k, |p| {
            for (i, (label, cmd, destructive)) in m.items.iter().enumerate() {
                let row = rect(6.0, 6.0 + i as f32 * row_h, w - 12.0, row_h);
                let col = if *destructive { pal.bad } else { pal.text };
                p.text(
                    label,
                    row.inset(12.0, 0.0),
                    TextStyle {
                        size: t.menu_text_size,
                        weight: 500,
                        align: Align::Left,
                        color: col,
                        wrap: false,
                    },
                );
                local_hits.push(HitZone {
                    rect: row.offset(x, y),
                    action: HitAction::ContextAction(*cmd),
                });
            }
        });
        self.menu_hits_cache = local_hits.clone();
        self.hits.extend(local_hits);
    }
}

fn make_surface_style(gfx: &Rc<Gfx>, scale: f32) -> windows::core::Result<GlassStyle> {
    // Cheap single-pass translucent glass (zero per-pill HostBackdropBlur compositor passes).
    GlassStyle::new(gfx, Backdrop::Solid, scale, 0.40)
}

fn make_overlay_style(gfx: &Rc<Gfx>, scale: f32) -> windows::core::Result<GlassStyle> {
    let c = &gfx.compositor;
    let backdrop = c
        .CreateBackdropBrush()
        .ok()
        .and_then(|below| {
            let src = CompositionEffectSourceParameter::Create(h!("below")).ok()?;
            let blur = Effect::blur(src.cast::<IGraphicsEffectSource>().ok()?, 16.0 * scale);
            let brush = c.CreateEffectFactory(&blur).ok()?.CreateBrush().ok()?;
            brush.SetSourceParameter(h!("below"), &below).ok()?;
            brush.cast::<CompositionBrush>().ok()
        })
        .map(Backdrop::Wallpaper)
        .unwrap_or(Backdrop::Solid);
    GlassStyle::new(gfx, backdrop, scale, 0.56)
}

fn surface_palette(p: &Palette) -> Palette {
    let mut out = *p;
    // Transparent backing brush so the gradient tint delivers sleek frosted glass without opaque walls.
    out.solid = Color::BLACK.alpha(0.0);
    if p.dark {
        out.tint = (
            Color::from_hsl(224.0, 0.24, 0.14).alpha(0.54),
            Color::from_hsl(226.0, 0.28, 0.08).alpha(0.62),
        );
        out.rim = Color::WHITE.alpha(0.20);
    } else {
        out.tint = (
            Color::WHITE.alpha(0.68),
            Color::from_hsl(216.0, 0.28, 0.94).alpha(0.62),
        );
        out.rim = Color::WHITE.alpha(0.86);
    }
    out
}

fn overlay_palette(p: &Palette) -> Palette {
    let mut out = *p;
    if p.dark {
        out.tint = (
            Color::from_hsl(224.0, 0.24, 0.11).alpha(0.80),
            Color::from_hsl(228.0, 0.26, 0.07).alpha(0.86),
        );
        out.solid = Color::from_hsl(224.0, 0.22, 0.11).alpha(0.92);
    } else {
        out.tint = (
            Color::WHITE.alpha(0.84),
            Color::from_hsl(216.0, 0.24, 0.94).alpha(0.88),
        );
        out.solid = Color::from_hsl(216.0, 0.22, 0.96).alpha(0.94);
    }
    out
}

fn paint_slot_icon_only(
    p: &mut Painter,
    slot: &Slot,
    r: Rect,
    icons: &mut IconStore,
    pal: &Palette,
) {
    let radius = r.w * 0.225;
    match slot {
        Slot::App(app) => {
            if let Some(bmp) = icons.get(app) {
                p.image_fit(&bmp, r, 1.0);
            } else {
                let (c1, c2) = monogram_colors(&app.name);
                p.fill_gradient(r, radius, &[(0.0, c1), (1.0, c2)], false);
                p.stroke(r, radius, 1.0, Color::WHITE.alpha(0.28));
                let letter: String = app.name.chars().take(1).collect::<String>().to_uppercase();
                p.text(
                    &letter,
                    r,
                    TextStyle {
                        size: r.h * 0.44,
                        weight: 700,
                        align: Align::Center,
                        color: Color::WHITE,
                        wrap: false,
                    },
                );
            }
        }
        Slot::Folder(folder) => {
            p.fill(
                r,
                radius,
                if pal.dark {
                    Color::WHITE.alpha(0.18)
                } else {
                    Color::BLACK.alpha(0.12)
                },
            );
            p.stroke(r, radius, 1.0, Color::WHITE.alpha(0.26));
            let pad = r.w * 0.13;
            let gap = r.w * 0.06;
            let mini = (r.w - pad * 2.0 - gap * 2.0) / 3.0;
            for (i, item) in folder.items.iter().take(9).enumerate() {
                let col = (i % 3) as f32;
                let row = (i / 3) as f32;
                let mr = rect(
                    r.x + pad + col * (mini + gap),
                    r.y + pad + row * (mini + gap),
                    mini,
                    mini,
                );
                if let Some(bmp) = icons.get(item) {
                    p.image_fit(&bmp, mr, 1.0);
                } else {
                    let (c1, c2) = monogram_colors(&item.name);
                    p.fill_gradient(mr, mini * 0.25, &[(0.0, c1), (1.0, c2)], false);
                }
            }
        }
    }
}

fn paint_delete_badge(p: &mut Painter, cx: f32, cy: f32, bad: Color) {
    p.circle(cx + 7.0, cy + 7.0, 9.5, bad);
    p.fill(rect(cx + 2.5, cy + 5.9, 9.0, 2.2), 1.1, Color::WHITE);
}

fn paint_delete_badge_small(p: &mut Painter, cx: f32, cy: f32, bad: Color) {
    p.circle(cx + 5.0, cy + 5.0, 7.5, bad);
    p.fill(rect(cx + 1.5, cy + 4.1, 7.0, 1.8), 0.9, Color::WHITE);
}

#[allow(clippy::too_many_arguments)]
fn paint_option_row(
    p: &mut Painter,
    r: Rect,
    title: &str,
    subtitle: &str,
    active: bool,
    pal: &Palette,
    typo: &Typography,
    dm: &DrawerMetrics,
) {
    p.fill(
        r,
        11.0,
        if active {
            pal.accent.alpha(0.28)
        } else {
            pal.card
        },
    );
    p.stroke(
        r,
        11.0,
        1.0,
        if active {
            pal.accent.alpha(0.75)
        } else {
            pal.line
        },
    );
    let top_pad = ((r.h - (dm.option_title_h + dm.option_sub_h + 1.0)) * 0.5).max(4.0);
    p.text(
        title,
        rect(
            r.x + 12.0,
            r.y + top_pad,
            (r.w - 44.0).max(20.0),
            dm.option_title_h,
        ),
        TextStyle {
            size: typo.drawer_row_title_size,
            weight: 600,
            align: Align::Left,
            color: pal.text,
            wrap: false,
        },
    );
    p.text(
        subtitle,
        rect(
            r.x + 12.0,
            r.y + top_pad + dm.option_title_h + 1.0,
            (r.w - 44.0).max(20.0),
            dm.option_sub_h,
        ),
        TextStyle {
            size: typo.drawer_row_sub_size,
            weight: 400,
            align: Align::Left,
            color: pal.dim,
            wrap: false,
        },
    );
    if active {
        p.icon(
            '\u{E73E}',
            rect(r.right() - 30.0, r.y, 24.0, r.h),
            13.0,
            pal.accent,
        );
    }
}
