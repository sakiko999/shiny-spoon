use crate::background::BackgroundEngine;
use crate::icons::{monogram_colors, IconStore};
use crate::win_util::MonitorInfo;
use deck_core::layout::ScreenLayout;
use deck_core::model::{
    AppItem, BackgroundConfig, BackgroundKind, Board, BuiltinPreset, CustomBgType, HotkeySpec,
    ItemLocation, MotionSpeedPref, MotionStylePref, Slot, ThemeMode,
};
use deck_core::search::SearchResult;
use deck_core::store::format_hotkey;
use smooth_compose::glass::{fade, go, put, scale, span, ui_color};
use smooth_compose::parts::Caret;
use smooth_compose::play::{bloom, dip, hop, Held};
use smooth_compose::{Align, Bitmap, Gfx, Glass, GlassStyle, Layer, Painter, Shape, TextStyle};
use smooth_motion::{Motion, Spring};
use smooth_shapes::color::{rgb, Color, Palette};
use smooth_shapes::{rect, Rect};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{h, Interface};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    AnimationIterationBehavior, ContainerVisual, SpriteVisual, Visual,
};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows_numerics::{Vector2, Vector3};

#[derive(Clone, Debug, PartialEq)]
pub enum DrawerMode {
    BackgroundStudio,
    AddApp { filter: String, scroll: usize },
    Settings,
    EditItem { loc: ItemLocation, name: String, target_summary: String, icon_path: Option<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitAction {
    ToggleEdit,
    OpenAddDrawer,
    OpenBgDrawer,
    OpenSettingsDrawer,
    CloseDrawer,
    FocusSearch,
    ClearSearch,
    SelectPage(usize),
    SelectBg(BackgroundKind),
    UploadBg(CustomBgType),
    DeleteCustomBg(String),
    ToggleParallax,
    AddCatalogApp(usize),
    AddCustomFile,
    NewEmptyPage,
    SetHotkey(HotkeySpec),
    SetGrid(usize, usize),
    SetMotionStyle(MotionStylePref),
    SetMotionSpeed(MotionSpeedPref),
    SetTheme(ThemeMode),
    ToggleCloseOnLaunch,
    ToggleStartup,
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
    EditItem,
    ToggleEditMode,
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

struct TileVisual {
    outer: ContainerVisual,
    jiggle: ContainerVisual,
    halo: SpriteVisual,
    layer: Layer,
    size_dip: (f32, f32),
    pos_px: (f32, f32),
    is_jiggling: bool,
}

impl TileVisual {
    fn new(gfx: &Rc<Gfx>, w_dip: f32, h_dip: f32, scale: f32) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let outer = c.CreateContainerVisual()?;
        let jiggle = c.CreateContainerVisual()?;
        let halo = c.CreateSpriteVisual()?;
        let layer = gfx.layer()?;

        let (pw, ph) = (w_dip * scale, h_dip * scale);
        outer.SetSize(Vector2 { X: pw, Y: ph })?;
        jiggle.SetSize(Vector2 { X: pw, Y: ph })?;
        jiggle.SetCenterPoint(Vector3 { X: pw * 0.5, Y: ph * 0.5, Z: 0.0 })?;

        let halo_pad = 10.0 * scale;
        halo.SetSize(Vector2 { X: pw + halo_pad * 2.0, Y: ph + halo_pad * 2.0 })?;
        halo.SetOffset(Vector3 { X: -halo_pad, Y: -halo_pad, Z: 0.0 })?;
        halo.SetCenterPoint(Vector3 { X: pw * 0.5 + halo_pad, Y: ph * 0.5 + halo_pad, Z: 0.0 })?;
        halo.SetBrush(&c.CreateColorBrushWithColor(ui_color(Color::WHITE.alpha(0.0)))?)?;
        halo.SetOpacity(0.0)?;

        jiggle.Children()?.InsertAtTop(&halo)?;
        jiggle.Children()?.InsertAtTop(&layer.visual)?;
        outer.Children()?.InsertAtTop(&jiggle)?;

        Ok(Self {
            outer,
            jiggle,
            halo,
            layer,
            size_dip: (w_dip, h_dip),
            pos_px: (0.0, 0.0),
            is_jiggling: false,
        })
    }

    fn set_pos(&mut self, x_px: f32, y_px: f32, spring: Option<Spring>) {
        if (self.pos_px.0 - x_px).abs() < 0.5 && (self.pos_px.1 - y_px).abs() < 0.5 {
            return;
        }
        self.pos_px = (x_px, y_px);
        let _ = go(&self.outer, h!("Offset.X"), None, x_px, spring, Duration::ZERO);
        let _ = go(&self.outer, h!("Offset.Y"), None, y_px, spring, Duration::ZERO);
    }

    fn set_jiggle(&mut self, on: bool, seed: usize, pal: &Palette) {
        if self.is_jiggling == on {
            return;
        }
        self.is_jiggling = on;
        let _ = pal;
        if on {
            let Ok(c) = self.jiggle.Compositor() else { return };
            let Ok(anim) = c.CreateScalarKeyFrameAnimation() else { return };
            let deg = 1.9 + ((seed % 5) as f32) * 0.25;
            let _ = anim.InsertKeyFrame(0.0, -deg);
            let _ = anim.InsertKeyFrame(0.5, deg);
            let _ = anim.InsertKeyFrame(1.0, -deg);
            let dur_ms = 240 + (seed % 7) * 18;
            let _ = anim.SetDuration(span(Duration::from_millis(dur_ms as u64)));
            let _ = anim.SetIterationBehavior(AnimationIterationBehavior::Forever);
            let _ = self.jiggle.StartAnimation(h!("RotationAngleInDegrees"), &anim);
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
        let _ = fade(&self.halo, None, if on { 1.0 } else { 0.0 }, Duration::from_millis(120), Duration::ZERO);
        let _ = scale(&self.jiggle, None, if on { 1.12 } else { 1.0 }, spring, Duration::ZERO);
    }

    fn set_hover(&self, hovered: bool, spring: Option<Spring>) {
        let _ = scale(&self.jiggle, None, if hovered { 1.07 } else { 1.0 }, spring, Duration::ZERO);
    }

    fn set_pressed(&self, down: bool, spring: Option<Spring>) {
        let _ = scale(&self.jiggle, None, if down { 0.91 } else { 1.0 }, spring, Duration::ZERO);
    }

    fn trigger_hop(&self, motion: Motion) {
        if let Ok(v) = self.jiggle.cast::<Visual>() {
            let _ = hop(&v, 18.0, motion.hop());
        }
    }

    fn trigger_bounce(&self, motion: Motion) {
        let _ = scale(&self.jiggle, Some(1.16), 1.0, motion.bounce(), Duration::ZERO);
    }

    fn trigger_dip(&self, motion: Motion) {
        if let Ok(v) = self.jiggle.cast::<Visual>() {
            let _ = dip(&v, 10.0, motion.bounce());
        }
    }
}

pub struct ContextMenuState {
    pub origin_dip: (f32, f32),
    pub items: Vec<(String, ContextCmd, bool)>, // (label, cmd, destructive)
}

pub struct Scene {
    pub gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    pub bg: BackgroundEngine,
    pub monitor: MonitorInfo,
    pub scale: f32,
    pub pal: Palette,
    style_surface: GlassStyle,
    style_over: GlassStyle,

    // Chrome
    chrome_root: ContainerVisual,
    search_glass: Glass,
    search_layer: Layer,
    search_caret: Caret,
    edit_glass: Glass,
    edit_layer: Layer,
    add_glass: Glass,
    add_layer: Layer,
    bg_glass: Glass,
    bg_layer: Layer,
    settings_glass: Glass,
    settings_layer: Layer,

    // Pages
    pages_viewport: ContainerVisual,
    pages_strip: ContainerVisual,
    page_tiles: HashMap<String, TileVisual>,
    dock_glass: Glass,
    dock_tiles_root: ContainerVisual,
    dock_tiles: HashMap<String, TileVisual>,
    dots_glass: Glass,
    dots_layer: Layer,

    // Search results overlay
    search_root: ContainerVisual,
    search_tiles: Vec<(String, TileVisual)>,

    // Folder modal
    folder_dim: SpriteVisual,
    folder_glass: Glass,
    folder_header: Layer,
    folder_caret: Caret,
    folder_tiles_root: ContainerVisual,
    folder_tiles: HashMap<String, TileVisual>,
    folder_open: bool,

    // Right slide-in drawer
    drawer_glass: Glass,
    drawer_layer: Layer,
    drawer_caret: Caret,
    drawer_open: bool,

    // Context menu
    menu_glass: Glass,
    menu_layer: Layer,

    // Drag & FX layers
    drag_layer: ContainerVisual,
    held: Option<Held>,
    fx_layer: ContainerVisual,
    fx_items: Vec<(ContainerVisual, Instant)>,

    // Hit testing records generated directly from paint pass
    pub hits: Vec<HitZone>,
    pub dim_slider_rect: Option<Rect>,
    pub layout: ScreenLayout,
    current_page_visual: usize,
    pages_strip_x: f32,
    last_hovered_key: Option<String>,
    last_merge_key: Option<String>,
}

impl Scene {
    pub fn new(
        overlay_hwnd: isize,
        m: MonitorInfo,
        dark: bool,
        board: &Board,
    ) -> windows::core::Result<Self> {
        let gfx = Gfx::new()?;
        let c = &gfx.compositor;
        let target = unsafe {
            c.cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(crate::win_util::hwnd(overlay_hwnd), true)?
        };
        let root = c.CreateContainerVisual()?;
        let (pw, ph) = (m.w as f32, m.h as f32);
        root.SetSize(Vector2 { X: pw, Y: ph })?;
        target.SetRoot(&root)?;

        let scale = m.scale;
        let bg = BackgroundEngine::new(&gfx, m.w as u32, m.h as u32, scale)?;
        root.Children()?.InsertAtTop(&bg.root)?;

        let accent = bg.accent_color.unwrap_or_else(|| rgb(0x529dff));
        let pal = Palette::new(dark, accent, 0.72);
        let style_surface = GlassStyle::new(&gfx, smooth_compose::Backdrop::Live, scale, 0.52)?;
        let style_over = GlassStyle::new(&gfx, smooth_compose::Backdrop::Solid, scale, 0.62)?;

        let (dw, dh) = m.dip_size();
        let layout = ScreenLayout::compute(
            dw,
            dh,
            board.settings.cols,
            board.settings.rows,
            board.settings.icon_size,
            board.dock.len(),
            board.pages.len(),
        );

        let make_glass = |over: bool| -> windows::core::Result<Glass> {
            let g = Glass::new(&gfx, (pw, ph))?;
            if over {
                g.over()?;
                g.style(&style_over, &pal)?;
            } else {
                g.style(&style_surface, &pal)?;
            }
            Ok(g)
        };

        // Pages viewport (clipped)
        let pages_viewport = c.CreateContainerVisual()?;
        pages_viewport.SetSize(Vector2 { X: pw, Y: ph })?;
        pages_viewport.SetCenterPoint(Vector3 { X: pw * 0.5, Y: ph * 0.5, Z: 0.0 })?;
        let pages_strip = c.CreateContainerVisual()?;
        pages_strip.SetSize(Vector2 { X: pw * 20.0, Y: ph })?;
        pages_viewport.Children()?.InsertAtTop(&pages_strip)?;
        root.Children()?.InsertAtTop(&pages_viewport)?;

        // Search results layer
        let search_root = c.CreateContainerVisual()?;
        search_root.SetSize(Vector2 { X: pw, Y: ph })?;
        search_root.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&search_root)?;

        // Chrome
        let chrome_root = c.CreateContainerVisual()?;
        chrome_root.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&chrome_root)?;

        let search_glass = make_glass(false)?;
        let search_layer = gfx.layer()?;
        let search_caret = Caret::new(&gfx, pal.accent)?;
        search_caret.visual.SetIsVisible(false)?;
        search_glass.content.Children()?.InsertAtTop(&search_layer.visual)?;
        search_glass.content.Children()?.InsertAtTop(&search_caret.visual)?;
        chrome_root.Children()?.InsertAtTop(&search_glass.root)?;

        let edit_glass = make_glass(false)?;
        let edit_layer = gfx.layer()?;
        edit_glass.content.Children()?.InsertAtTop(&edit_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&edit_glass.root)?;

        let add_glass = make_glass(false)?;
        let add_layer = gfx.layer()?;
        add_glass.content.Children()?.InsertAtTop(&add_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&add_glass.root)?;

        let bg_glass = make_glass(false)?;
        let bg_layer = gfx.layer()?;
        bg_glass.content.Children()?.InsertAtTop(&bg_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&bg_glass.root)?;

        let settings_glass = make_glass(false)?;
        let settings_layer = gfx.layer()?;
        settings_glass.content.Children()?.InsertAtTop(&settings_layer.visual)?;
        chrome_root.Children()?.InsertAtTop(&settings_glass.root)?;

        // Page dots
        let dots_glass = make_glass(false)?;
        let dots_layer = gfx.layer()?;
        dots_glass.content.Children()?.InsertAtTop(&dots_layer.visual)?;
        root.Children()?.InsertAtTop(&dots_glass.root)?;

        // Dock
        let dock_glass = make_glass(false)?;
        let dock_tiles_root = c.CreateContainerVisual()?;
        dock_tiles_root.SetSize(Vector2 { X: pw, Y: ph })?;
        dock_glass.above.Children()?.InsertAtTop(&dock_tiles_root)?;
        root.Children()?.InsertAtTop(&dock_glass.root)?;

        // Folder modal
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
        folder_glass.content.Children()?.InsertAtTop(&folder_header.visual)?;
        folder_glass.content.Children()?.InsertAtTop(&folder_caret.visual)?;
        folder_glass.content.Children()?.InsertAtTop(&folder_tiles_root)?;
        root.Children()?.InsertAtTop(&folder_glass.root)?;

        // Slide-in drawer
        let drawer_glass = make_glass(true)?;
        let drawer_layer = gfx.layer()?;
        let drawer_caret = Caret::new(&gfx, pal.accent)?;
        drawer_caret.visual.SetIsVisible(false)?;
        drawer_glass.content.Children()?.InsertAtTop(&drawer_layer.visual)?;
        drawer_glass.content.Children()?.InsertAtTop(&drawer_caret.visual)?;
        root.Children()?.InsertAtTop(&drawer_glass.root)?;

        // Context menu
        let menu_glass = make_glass(true)?;
        let menu_layer = gfx.layer()?;
        menu_glass.content.Children()?.InsertAtTop(&menu_layer.visual)?;
        root.Children()?.InsertAtTop(&menu_glass.root)?;

        // Drag & FX layers
        let fx_layer = c.CreateContainerVisual()?;
        fx_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&fx_layer)?;

        let drag_layer = c.CreateContainerVisual()?;
        drag_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&drag_layer)?;

        let mut scene = Self {
            gfx,
            _target: target,
            root,
            bg,
            monitor: m,
            scale,
            pal,
            style_surface,
            style_over,
            chrome_root,
            search_glass,
            search_layer,
            search_caret,
            edit_glass,
            edit_layer,
            add_glass,
            add_layer,
            bg_glass,
            bg_layer,
            settings_glass,
            settings_layer,
            pages_viewport,
            pages_strip,
            page_tiles: HashMap::new(),
            dock_glass,
            dock_tiles_root,
            dock_tiles: HashMap::new(),
            dots_glass,
            dots_layer,
            search_root,
            search_tiles: Vec::new(),
            folder_dim,
            folder_glass,
            folder_header,
            folder_caret,
            folder_tiles_root,
            folder_tiles: HashMap::new(),
            folder_open: false,
            drawer_glass,
            drawer_layer,
            drawer_caret,
            drawer_open: false,
            menu_glass,
            menu_layer,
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
        scene.bg.apply(&board.background);
        scene.refresh_palette(dark);
        Ok(scene)
    }

    pub fn refresh_palette(&mut self, dark: bool) {
        let accent = self.bg.accent_color.unwrap_or_else(|| rgb(0x529dff));
        let pal = Palette::new(dark, accent, 0.72);
        self.pal = pal;
        if let Ok(st) = GlassStyle::new(&self.gfx, smooth_compose::Backdrop::Live, self.scale, 0.52) {
            self.style_surface = st;
        }
        if let Ok(st) = GlassStyle::new(&self.gfx, smooth_compose::Backdrop::Solid, self.scale, 0.62) {
            self.style_over = st;
        }
        for g in [
            &self.search_glass,
            &self.edit_glass,
            &self.add_glass,
            &self.bg_glass,
            &self.settings_glass,
            &self.dots_glass,
            &self.dock_glass,
        ] {
            let _ = g.style(&self.style_surface, &self.pal);
        }
        for g in [&self.folder_glass, &self.drawer_glass, &self.menu_glass] {
            let _ = g.style(&self.style_over, &self.pal);
        }
    }

    pub fn resize(&mut self, m: MonitorInfo, board: &Board, dark: bool) {
        self.monitor = m;
        self.scale = m.scale;
        let (pw, ph) = (m.w as f32, m.h as f32);
        let _ = self.root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.chrome_root.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.pages_viewport.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.pages_viewport.SetCenterPoint(Vector3 { X: pw * 0.5, Y: ph * 0.5, Z: 0.0 });
        let _ = self.pages_strip.SetSize(Vector2 { X: pw * 20.0, Y: ph });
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
            &self.dots_glass,
            &self.dock_glass,
            &self.folder_glass,
            &self.drawer_glass,
            &self.menu_glass,
        ] {
            let _ = g.resize_overlay(pw, ph);
        }
        self.bg.resize(m.w as u32, m.h as u32, m.scale, &board.background);
        self.refresh_palette(dark);
        self.recompute_layout(board);
        self.pages_strip_x = -(self.current_page_visual as f32) * m.w as f32;
        let _ = put(&self.pages_strip, h!("Offset.X"), self.pages_strip_x);
    }

    pub fn recompute_layout(&mut self, board: &Board) {
        let (dw, dh) = self.monitor.dip_size();
        self.layout = ScreenLayout::compute(
            dw,
            dh,
            board.settings.cols,
            board.settings.rows,
            board.settings.icon_size,
            board.dock.len(),
            board.pages.len(),
        );
    }

    pub fn animate_open(&mut self, motion: Motion) {
        self.bg.set_visible(true);
        let _ = fade(&self.root, Some(0.0), 1.0, motion.content_in(), Duration::ZERO);
        let _ = scale(&self.pages_viewport, Some(1.06), 1.0, motion.panel(), Duration::ZERO);
        let _ = go(&self.dock_glass.root, h!("Offset.Y"), Some(56.0 * self.scale), 0.0, motion.panel(), Duration::ZERO);
        let _ = fade(&self.chrome_root, Some(0.0), 1.0, motion.content_in(), Duration::from_millis(30));
    }

    pub fn animate_close(&mut self, motion: Motion) -> Duration {
        let d = motion.content_out().max(Duration::from_millis(120));
        let _ = fade(&self.root, None, 0.0, d, Duration::ZERO);
        let _ = scale(&self.pages_viewport, None, 1.04, motion.retreat(), Duration::ZERO);
        let _ = go(&self.dock_glass.root, h!("Offset.Y"), None, 32.0 * self.scale, motion.retreat(), Duration::ZERO);
        d
    }

    pub fn apply_background(&mut self, cfg: &BackgroundConfig, dark: bool) {
        self.bg.apply(cfg);
        self.refresh_palette(dark);
    }

    pub fn gc_fx(&mut self, now: Instant) {
        let _ = self.folder_glass.tick(now);
        let _ = self.drawer_glass.tick(now);
        let _ = self.menu_glass.tick(now);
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
            || self.folder_glass.leaving()
            || self.drawer_glass.leaving()
            || self.menu_glass.leaving()
    }

    pub fn spawn_bloom(&mut self, r_dip: Rect, radius_dip: f32, at_dip: (f32, f32), motion: Motion) {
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
            self.pal.accent.alpha(0.35),
            d,
        ) {
            let _ = self.fx_layer.Children().and_then(|kids| kids.InsertAtTop(&v));
            self.fx_items.push((v, Instant::now() + d + Duration::from_millis(40)));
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

    fn apply_hover(&self, key: &str, on: bool, motion: Motion) {
        if let Some(t) = self.page_tiles.get(key) {
            t.set_hover(on, motion.feedback());
        } else if let Some(t) = self.dock_tiles.get(key) {
            t.set_hover(on, motion.feedback());
        } else if let Some(t) = self.folder_tiles.get(key) {
            t.set_hover(on, motion.feedback());
        } else if let Some((_, t)) = self.search_tiles.iter().find(|(id, _)| id == key) {
            t.set_hover(on, motion.feedback());
        }
    }

    pub fn set_pressed(&self, key: &str, down: bool, motion: Motion) {
        if let Some(t) = self.page_tiles.get(key) {
            t.set_pressed(down, motion.feedback());
        } else if let Some(t) = self.dock_tiles.get(key) {
            t.set_pressed(down, motion.feedback());
        } else if let Some(t) = self.folder_tiles.get(key) {
            t.set_pressed(down, motion.feedback());
        }
    }

    pub fn trigger_hop(&self, key: &str, motion: Motion) {
        if let Some(t) = self.page_tiles.get(key) {
            t.trigger_hop(motion);
        } else if let Some(t) = self.dock_tiles.get(key) {
            t.trigger_hop(motion);
        } else if let Some(t) = self.folder_tiles.get(key) {
            t.trigger_hop(motion);
        }
    }

    pub fn trigger_bounce(&self, key: &str, motion: Motion) {
        if let Some(t) = self.page_tiles.get(key) {
            t.trigger_bounce(motion);
        } else if let Some(t) = self.dock_tiles.get(key) {
            t.trigger_bounce(motion);
        }
    }

    pub fn trigger_dip(&self, key: &str, motion: Motion) {
        if let Some(t) = self.page_tiles.get(key) {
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
            }
        }
        if let Some(ref k) = key {
            if let Some(t) = self.page_tiles.get(k) {
                t.set_merge_highlight(true, self.pal.accent, motion.feedback());
            }
        }
        self.last_merge_key = key;
    }

    pub fn start_drag_visual(&mut self, item_or_folder: &Slot, icons: &mut IconStore, grip_dip: (f32, f32), motion: Motion) {
        self.stop_drag_visual(motion);
        let sz = self.layout.icon_size;
        let k = self.scale;
        let off = self.gfx.offscreen((sz * k).ceil() as u32, (sz * k).ceil() as u32, k, |p| {
            paint_slot_icon_only(p, item_or_folder, rect(0.0, 0.0, sz, sz), icons, &self.pal);
        });
        let Ok(bgra) = off else { return };
        let bmp = Bitmap::new((sz * k).ceil() as u32, (sz * k).ceil() as u32, bgra);
        if let Ok(h) = Held::new(
            &self.gfx,
            &bmp,
            (sz * k, sz * k),
            (grip_dip.0 * k, grip_dip.1 * k),
            k,
            motion.bounce(),
        ) {
            let _ = self.drag_layer.Children().and_then(|kids| kids.InsertAtTop(&h.root));
            self.held = Some(h);
        }
    }

    pub fn move_drag_visual(&self, cursor_dip: (f32, f32), vx_dip: f32, motion: Motion) {
        if let Some(ref h) = self.held {
            let _ = h.at(cursor_dip.0 * self.scale, cursor_dip.1 * self.scale);
            let lean = (vx_dip * 0.025).clamp(-14.0, 14.0);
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
        folder_editing_title: bool,
        folder_title_draft: &str,
        drawer: Option<&DrawerMode>,
        catalog: &[AppItem],
        menu: Option<&ContextMenuState>,
        dragging_id: Option<&str>,
        drag_preview: Option<(usize, usize)>,
        motion: Motion,
    ) {
        self.gc_fx(Instant::now());
        self.recompute_layout(board);
        self.hits.clear();
        self.dim_slider_rect = None;

        let searching = !search_query.trim().is_empty();
        self.sync_chrome(edit_mode, search_query, search_focused, drawer, motion);
        self.sync_pages(board, icons, current_page, edit_mode, searching, dragging_id, drag_preview, motion);
        self.sync_dots(board, current_page, searching, motion);
        self.sync_dock(board, icons, edit_mode, dragging_id, motion);
        self.sync_search(searching, search_results, icons, motion);
        self.sync_folder(board, icons, open_folder, edit_mode, folder_editing_title, folder_title_draft, dragging_id, motion);
        self.sync_drawer(board, icons, drawer, catalog, motion);
        self.sync_menu(menu, motion);
    }

    fn place_glass(&self, g: &Glass, r_dip: Rect, radius_dip: f32, spring: Option<Spring>) {
        let k = self.scale;
        let _ = g.show();
        let _ = g.move_to(Shape { rect: r_dip.scale(k), radius: radius_dip * k }, spring);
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
        let pal = self.pal;

        // Search pill
        self.place_glass(&self.search_glass, l.search_pill, l.search_pill.h * 0.5, None);
        let _ = self.search_layer.visual.SetOffset(Vector3 {
            X: l.search_pill.x * k,
            Y: l.search_pill.y * k,
            Z: 0.0,
        });
        let _ = self.search_layer.paint(l.search_pill.w, l.search_pill.h, k, |p| {
            p.icon('\u{E721}', rect(14.0, 0.0, 24.0, l.search_pill.h), 15.0, pal.dim);
            let txt_rect = rect(44.0, 0.0, l.search_pill.w - 82.0, l.search_pill.h);
            if search_query.is_empty() {
                p.text(
                    "Search apps...  (Type anywhere)",
                    txt_rect,
                    TextStyle { size: 13.5, weight: 400, align: Align::Left, color: pal.faint, wrap: false },
                );
            } else {
                p.text(
                    search_query,
                    txt_rect,
                    TextStyle { size: 14.0, weight: 500, align: Align::Left, color: pal.text, wrap: false },
                );
                // Clear button
                let clr = rect(l.search_pill.w - 36.0, 8.0, 28.0, 28.0);
                p.circle(clr.cx(), clr.cy(), 11.0, pal.track);
                p.icon('\u{E711}', clr, 10.0, pal.dim);
            }
        });
        self.hits.push(HitZone { rect: l.search_pill, action: HitAction::FocusSearch });
        if !search_query.is_empty() {
            let clr = rect(l.search_pill.right() - 38.0, l.search_pill.y + 6.0, 32.0, 32.0);
            self.hits.push(HitZone { rect: clr, action: HitAction::ClearSearch });
        }
        if search_focused && drawer.is_none() {
            let tw = self.gfx.shared.measure(search_query, 14.0, 500, None).0;
            let cx = (l.search_pill.x + 44.0 + tw + 1.0).min(l.search_pill.right() - 40.0);
            let _ = self.search_caret.visual.SetIsVisible(true);
            let _ = self.search_caret.place(rect(cx * k, (l.search_pill.y + 12.0) * k, 2.0 * k, 20.0 * k));
        } else {
            let _ = self.search_caret.visual.SetIsVisible(false);
        }

        // Top-right action pills
        let paint_pill = |this: &Self, g: &Glass, layer: &Layer, r_dip: Rect, active: bool, glyph: Option<char>, label: &str| {
            this.place_glass(g, r_dip, r_dip.h * 0.5, None);
            let _ = layer.visual.SetOffset(Vector3 { X: r_dip.x * k, Y: r_dip.y * k, Z: 0.0 });
            let _ = layer.paint(r_dip.w, r_dip.h, k, |p| {
                if active {
                    p.fill(p.area().inset(3.0, 3.0), (r_dip.h - 6.0) * 0.5, pal.accent.alpha(0.35));
                }
                let col = if active { pal.text } else { pal.text.alpha(0.92) };
                if let Some(ch) = glyph {
                    if label.is_empty() {
                        p.icon(ch, p.area(), 16.0, col);
                    } else {
                        p.icon(ch, rect(12.0, 0.0, 20.0, r_dip.h), 13.5, col);
                        p.text(
                            label,
                            rect(34.0, 0.0, r_dip.w - 42.0, r_dip.h),
                            TextStyle { size: 13.0, weight: 600, align: Align::Left, color: col, wrap: false },
                        );
                    }
                } else {
                    p.text(
                        label,
                        p.area(),
                        TextStyle { size: 13.0, weight: 600, align: Align::Center, color: col, wrap: false },
                    );
                }
            });
        };

        paint_pill(
            self,
            &self.edit_glass,
            &self.edit_layer,
            l.edit_btn,
            edit_mode,
            Some(if edit_mode { '\u{E73E}' } else { '\u{E70F}' }),
            if edit_mode { "Done" } else { "Edit" },
        );
        self.hits.push(HitZone { rect: l.edit_btn, action: HitAction::ToggleEdit });

        let add_on = matches!(drawer, Some(DrawerMode::AddApp { .. }));
        paint_pill(self, &self.add_glass, &self.add_layer, l.add_btn, add_on, Some('\u{E710}'), "Add");
        self.hits.push(HitZone { rect: l.add_btn, action: HitAction::OpenAddDrawer });

        let bg_on = matches!(drawer, Some(DrawerMode::BackgroundStudio));
        paint_pill(self, &self.bg_glass, &self.bg_layer, l.bg_btn, bg_on, Some('\u{E790}'), "");
        self.hits.push(HitZone { rect: l.bg_btn, action: HitAction::OpenBgDrawer });

        let set_on = matches!(drawer, Some(DrawerMode::Settings));
        paint_pill(self, &self.settings_glass, &self.settings_layer, l.settings_btn, set_on, Some('\u{E713}'), "");
        self.hits.push(HitZone { rect: l.settings_btn, action: HitAction::OpenSettingsDrawer });
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_pages(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        current_page: usize,
        edit_mode: bool,
        hidden: bool,
        dragging_id: Option<&str>,
        drag_preview: Option<(usize, usize)>,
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
            let _ = go(&self.pages_strip, h!("Offset.X"), None, target_x, motion.panel(), Duration::ZERO);
        }

        let mut alive = std::collections::HashSet::new();
        let pal = self.pal;
        let layout = self.layout.clone();

        for (pi, page) in board.pages.iter().enumerate() {
            let page_off_x = pi as f32 * self.monitor.w as f32;
            let preview_insert = drag_preview
                .filter(|(pp, _)| *pp == pi)
                .map(|(_, idx)| idx.min(page.slots.len()));
            let mut compact_idx = 0usize;

            for (si, slot) in page.slots.iter().enumerate() {
                let id = slot.id().to_string();
                alive.insert(id.clone());
                let is_dragged = dragging_id == Some(id.as_str());

                let visual_idx = if let Some(insert_idx) = preview_insert {
                    if is_dragged {
                        si
                    } else {
                        let vi = if compact_idx >= insert_idx {
                            compact_idx + 1
                        } else {
                            compact_idx
                        };
                        compact_idx += 1;
                        vi
                    }
                } else {
                    si
                };

                let tr = layout.tile_rect(visual_idx);

                let entry = if let Some(t) = self.page_tiles.get_mut(&id) {
                    t
                } else {
                    let Ok(t) = TileVisual::new(&self.gfx, tr.w, tr.h, k) else { continue };
                    let _ = self.pages_strip.Children().and_then(|kids| kids.InsertAtTop(&t.outer));
                    self.page_tiles.insert(id.clone(), t);
                    let t = self.page_tiles.get_mut(&id).unwrap();
                    t.pos_px = (page_off_x + tr.x * k, tr.y * k);
                    let _ = put(&t.outer, h!("Offset.X"), t.pos_px.0);
                    let _ = put(&t.outer, h!("Offset.Y"), t.pos_px.1);
                    t
                };

                entry.size_dip = (tr.w, tr.h);
                entry.set_pos(page_off_x + tr.x * k, tr.y * k, motion.follow());
                entry.set_jiggle(edit_mode && !is_dragged, si + pi * 17, &pal);
                let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

                let icon_sz = layout.icon_size;
                let _ = entry.layer.paint(tr.w, tr.h, k, |p| {
                    let icon_r = rect((tr.w - icon_sz) * 0.5, 8.0, icon_sz, icon_sz);
                    paint_slot_icon_only(p, slot, icon_r, icons, &pal);
                    let label_r = rect(2.0, icon_r.bottom() + 6.0, tr.w - 4.0, 22.0);
                    paint_label_with_shadow(p, slot.name(), label_r, 12.0, pal.text);
                    if edit_mode && !is_dragged {
                        paint_delete_badge(p, icon_r.x + 2.0, icon_r.y + 2.0, pal.bad);
                    }
                });
            }
        }

        // Remove stale visuals
        let dead: Vec<String> = self
            .page_tiles
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(t) = self.page_tiles.remove(&id) {
                let _ = self.pages_strip.Children().and_then(|kids| kids.Remove(&t.outer));
            }
        }
    }

    fn sync_dots(&mut self, board: &Board, current_page: usize, hidden: bool, _motion: Motion) {
        if hidden || board.pages.len() <= 1 {
            let _ = self.dots_glass.hide();
            return;
        }
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;
        self.place_glass(&self.dots_glass, l.dots_pill, l.dots_pill.h * 0.5, None);
        let _ = self.dots_layer.visual.SetOffset(Vector3 {
            X: l.dots_pill.x * k,
            Y: l.dots_pill.y * k,
            Z: 0.0,
        });
        let count = board.pages.len();
        let _ = self.dots_layer.paint(l.dots_pill.w, l.dots_pill.h, k, |p| {
            let pitch = 16.0;
            let start = (l.dots_pill.w - count as f32 * pitch) * 0.5;
            for i in 0..count {
                let cx = start + i as f32 * pitch + pitch * 0.5;
                let cy = l.dots_pill.h * 0.5;
                let active = i == current_page;
                p.circle(
                    cx,
                    cy,
                    if active { 4.2 } else { 3.2 },
                    if active { pal.text } else { pal.faint },
                );
            }
        });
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
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;

        self.place_glass(&self.dock_glass, l.dock_pill, 26.0, motion.panel());

        let mut alive = std::collections::HashSet::new();
        for (i, item) in board.dock.iter().enumerate() {
            let id = item.id.clone();
            alive.insert(id.clone());
            let r = l.dock_slot_rect(i);
            let is_dragged = dragging_id == Some(id.as_str());

            let entry = if let Some(t) = self.dock_tiles.get_mut(&id) {
                t
            } else {
                let Ok(t) = TileVisual::new(&self.gfx, r.w, r.h, k) else { continue };
                let _ = self.dock_tiles_root.Children().and_then(|kids| kids.InsertAtTop(&t.outer));
                self.dock_tiles.insert(id.clone(), t);
                let t = self.dock_tiles.get_mut(&id).unwrap();
                t.pos_px = (r.x * k, r.y * k);
                let _ = put(&t.outer, h!("Offset.X"), t.pos_px.0);
                let _ = put(&t.outer, h!("Offset.Y"), t.pos_px.1);
                t
            };

            entry.set_pos(r.x * k, r.y * k, motion.follow());
            entry.set_jiggle(edit_mode && !is_dragged, i + 101, &pal);
            let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

            let slot = Slot::App(item.clone());
            let _ = entry.layer.paint(r.w, r.h, k, |p| {
                paint_slot_icon_only(p, &slot, rect(0.0, 0.0, r.w, r.h), icons, &pal);
                if edit_mode && !is_dragged {
                    paint_delete_badge(p, 2.0, 2.0, pal.bad);
                }
            });
        }

        let dead: Vec<String> = self
            .dock_tiles
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(t) = self.dock_tiles.remove(&id) {
                let _ = self.dock_tiles_root.Children().and_then(|kids| kids.Remove(&t.outer));
            }
        }
    }

    fn sync_search(
        &mut self,
        searching: bool,
        results: &[SearchResult],
        icons: &mut IconStore,
        _motion: Motion,
    ) {
        let _ = self.search_root.SetIsVisible(searching);
        if !searching {
            return;
        }
        for (_, t) in self.search_tiles.drain(..) {
            let _ = self.search_root.Children().and_then(|kids| kids.Remove(&t.outer));
        }
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;
        let icon_sz = l.icon_size;

        for (i, res) in results.iter().take(24).enumerate() {
            let tr = l.search_tile_rect(i);
            let Ok(t) = TileVisual::new(&self.gfx, tr.w, tr.h, k) else { continue };
            let _ = put(&t.outer, h!("Offset.X"), tr.x * k);
            let _ = put(&t.outer, h!("Offset.Y"), tr.y * k);
            let slot = Slot::App(res.item.clone());
            let _ = t.layer.paint(tr.w, tr.h, k, |p| {
                let ir = rect((tr.w - icon_sz) * 0.5, 6.0, icon_sz, icon_sz);
                paint_slot_icon_only(p, &slot, ir, icons, &pal);
                let lr = rect(2.0, ir.bottom() + 6.0, tr.w - 4.0, 20.0);
                paint_label_with_shadow(p, &res.item.name, lr, 12.0, pal.text);
                if let Some(ref f) = res.folder_name {
                    p.text(
                        f,
                        rect(2.0, lr.bottom() - 2.0, tr.w - 4.0, 14.0),
                        TextStyle { size: 10.0, weight: 500, align: Align::Center, color: pal.dim, wrap: false },
                    );
                }
            });
            let _ = self.search_root.Children().and_then(|kids| kids.InsertAtTop(&t.outer));
            self.search_tiles.push((res.item.id.clone(), t));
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
                let _ = fade(&self.folder_dim, None, 0.0, Duration::from_millis(140), Duration::ZERO);
                let _ = self.folder_dim.SetIsVisible(false);
                let _ = self.folder_glass.pop_out(Duration::from_millis(130));
                let _ = self.folder_caret.visual.SetIsVisible(false);
            }
            for (_, t) in self.folder_tiles.drain() {
                let _ = self.folder_tiles_root.Children().and_then(|kids| kids.Remove(&t.outer));
            }
            return;
        };
        let Some(Slot::Folder(folder)) = board.pages.get(fp).and_then(|p| p.slots.get(fs)) else {
            return;
        };
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;
        let modal = l.folder_modal_rect(folder.items.len());

        let _ = self.folder_dim.SetIsVisible(true);
        let _ = fade(&self.folder_dim, None, 1.0, Duration::from_millis(160), Duration::ZERO);

        if !self.folder_open {
            self.folder_open = true;
            // Morph smoothly from folder icon's screen position to center modal!
            let src_r = l.slot_icon_rect(fs);
            let _ = self.folder_glass.show();
            let _ = self.folder_glass.move_to(Shape { rect: src_r.scale(k), radius: 22.0 * k }, None);
            let _ = self.folder_glass.move_to(Shape { rect: modal.scale(k), radius: 30.0 * k }, motion.panel());
        } else {
            self.place_glass(&self.folder_glass, modal, 30.0, motion.panel());
        }

        // Folder header title
        let title_r = l.folder_title_rect(modal);
        let _ = self.folder_header.visual.SetOffset(Vector3 {
            X: title_r.x * k,
            Y: title_r.y * k,
            Z: 0.0,
        });
        let shown_title = if editing_title { title_draft } else { &folder.name };
        let _ = self.folder_header.paint(title_r.w, title_r.h, k, |p| {
            if editing_title {
                p.fill(p.area().inset(24.0, 2.0), 12.0, pal.well);
                p.stroke(p.area().inset(24.0, 2.0), 12.0, 1.2, pal.accent.alpha(0.75));
            }
            p.text(
                shown_title,
                p.area(),
                TextStyle { size: 22.0, weight: 600, align: Align::Center, color: pal.text, wrap: false },
            );
        });
        self.hits.push(HitZone {
            rect: title_r,
            action: HitAction::FolderTitleEdit,
        });
        if editing_title {
            let tw = self.gfx.shared.measure(title_draft, 22.0, 600, None).0;
            let cx = title_r.cx() + tw * 0.5 + 2.0;
            let _ = self.folder_caret.visual.SetIsVisible(true);
            let _ = self.folder_caret.place(rect(cx * k, (title_r.y + 9.0) * k, 2.0 * k, 26.0 * k));
        } else {
            let _ = self.folder_caret.visual.SetIsVisible(false);
        }

        // Folder inner icons
        let mut alive = std::collections::HashSet::new();
        let count = folder.items.len();
        let icon_sz = l.icon_size;
        for (i, item) in folder.items.iter().enumerate() {
            let id = item.id.clone();
            alive.insert(id.clone());
            let r = l.folder_item_rect(modal, i, count);
            let is_dragged = dragging_id == Some(id.as_str());

            let entry = if let Some(t) = self.folder_tiles.get_mut(&id) {
                t
            } else {
                let Ok(t) = TileVisual::new(&self.gfx, r.w, r.h, k) else { continue };
                let _ = self.folder_tiles_root.Children().and_then(|kids| kids.InsertAtTop(&t.outer));
                self.folder_tiles.insert(id.clone(), t);
                let t = self.folder_tiles.get_mut(&id).unwrap();
                t.pos_px = (r.x * k, r.y * k);
                let _ = put(&t.outer, h!("Offset.X"), t.pos_px.0);
                let _ = put(&t.outer, h!("Offset.Y"), t.pos_px.1);
                t
            };
            entry.set_pos(r.x * k, r.y * k, motion.follow());
            entry.set_jiggle(edit_mode && !is_dragged, i + 203, &pal);
            let _ = entry.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

            let slot = Slot::App(item.clone());
            let _ = entry.layer.paint(r.w, r.h, k, |p| {
                let ir = rect((r.w - icon_sz) * 0.5, 8.0, icon_sz, icon_sz);
                paint_slot_icon_only(p, &slot, ir, icons, &pal);
                let lr = rect(2.0, ir.bottom() + 6.0, r.w - 4.0, 22.0);
                paint_label_with_shadow(p, &item.name, lr, 12.0, pal.text);
                if edit_mode && !is_dragged {
                    paint_delete_badge(p, ir.x + 2.0, ir.y + 2.0, pal.bad);
                }
            });
        }

        let dead: Vec<String> = self
            .folder_tiles
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(t) = self.folder_tiles.remove(&id) {
                let _ = self.folder_tiles_root.Children().and_then(|kids| kids.Remove(&t.outer));
            }
        }
    }

    fn sync_drawer(
        &mut self,
        board: &Board,
        icons: &mut IconStore,
        drawer: Option<&DrawerMode>,
        catalog: &[AppItem],
        motion: Motion,
    ) {
        let Some(mode) = drawer else {
            if self.drawer_open {
                self.drawer_open = false;
                let _ = self.drawer_glass.pop_out(Duration::from_millis(140));
                let _ = self.drawer_caret.visual.SetIsVisible(false);
            }
            return;
        };

        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal;
        let dr = l.drawer_rect;

        if !self.drawer_open {
            self.drawer_open = true;
            let start = rect(l.screen_w + 24.0, dr.y, dr.w, dr.h);
            let _ = self.drawer_glass.show();
            let _ = self.drawer_glass.move_to(Shape { rect: start.scale(k), radius: 24.0 * k }, None);
            let _ = self.drawer_glass.move_to(Shape { rect: dr.scale(k), radius: 24.0 * k }, motion.panel());
        } else {
            self.place_glass(&self.drawer_glass, dr, 24.0, motion.panel());
        }

        let _ = self.drawer_layer.visual.SetOffset(Vector3 { X: dr.x * k, Y: dr.y * k, Z: 0.0 });
        let _ = self.drawer_caret.visual.SetIsVisible(false);

        let mut local_hits: Vec<HitZone> = Vec::new();
        let mut local_slider: Option<Rect> = None;
        let mut caret_pos: Option<Rect> = None;
        let bg_err = self.bg.last_error.clone();
        let startup = crate::win_util::startup_enabled();

        let _ = self.drawer_layer.paint(dr.w, dr.h, k, |p| {
            let pad = 20.0;
            let inner_w = dr.w - pad * 2.0;

            let title = match mode {
                DrawerMode::BackgroundStudio => "Background Studio",
                DrawerMode::AddApp { .. } => "Add Apps & Shortcuts",
                DrawerMode::Settings => "SmoothDeck Settings",
                DrawerMode::EditItem { .. } => "Edit Entry",
            };
            p.text(
                title,
                rect(pad, 16.0, inner_w - 40.0, 32.0),
                TextStyle { size: 19.0, weight: 700, align: Align::Left, color: pal.text, wrap: false },
            );
            let close_r = rect(dr.w - pad - 30.0, 17.0, 30.0, 30.0);
            p.circle(close_r.cx(), close_r.cy(), 14.0, pal.track);
            p.icon('\u{E711}', close_r, 11.0, pal.text);
            local_hits.push(HitZone { rect: close_r.offset(dr.x, dr.y), action: HitAction::CloseDrawer });

            let mut y = 60.0;

            match mode {
                DrawerMode::BackgroundStudio => {
                    if let Some(ref err) = bg_err {
                        let br = rect(pad, y, inner_w, 44.0);
                        p.fill(br, 10.0, pal.bad.alpha(0.20));
                        p.stroke(br, 10.0, 1.0, pal.bad.alpha(0.55));
                        p.text(
                            err,
                            br.inset(10.0, 4.0),
                            TextStyle { size: 11.0, weight: 500, align: Align::Left, color: pal.text, wrap: true },
                        );
                        y += 52.0;
                    }

                    // Live Desktop Blur option
                    let live_on = matches!(board.background.active, BackgroundKind::LiveDesktopBlur);
                    let lr = rect(pad, y, inner_w, 46.0);
                    paint_option_row(p, lr, "Live Desktop Blur", "Windows 11 Acrylic backdrop", live_on, &pal);
                    local_hits.push(HitZone {
                        rect: lr.offset(dr.x, dr.y),
                        action: HitAction::SelectBg(BackgroundKind::LiveDesktopBlur),
                    });
                    y += 54.0;

                    p.text(
                        "Built-in Shader & 3D Scenes",
                        rect(pad, y, inner_w, 20.0),
                        TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false },
                    );
                    y += 24.0;

                    for preset in BuiltinPreset::ALL {
                        let on = matches!(board.background.active, BackgroundKind::BuiltinShader(x) if x == preset);
                        let pr = rect(pad, y, inner_w, 44.0);
                        paint_option_row(p, pr, preset.label(), preset.subtitle(), on, &pal);
                        local_hits.push(HitZone {
                            rect: pr.offset(dr.x, dr.y),
                            action: HitAction::SelectBg(BackgroundKind::BuiltinShader(preset)),
                        });
                        y += 50.0;
                    }

                    y += 6.0;
                    p.text(
                        "Dim Scrim & Parallax",
                        rect(pad, y, inner_w, 20.0),
                        TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false },
                    );
                    y += 24.0;

                    let slider_r = rect(pad, y, inner_w - 86.0, 26.0);
                    let track_r = rect(slider_r.x, slider_r.cy() - 3.0, slider_r.w, 6.0);
                    p.fill(track_r, 3.0, pal.track);
                    let frac = (board.background.dim_opacity / 0.78).clamp(0.0, 1.0);
                    p.fill(rect(track_r.x, track_r.y, track_r.w * frac, 6.0), 3.0, pal.accent);
                    p.circle(track_r.x + track_r.w * frac, track_r.cy(), 8.0, pal.text);
                    local_slider = Some(slider_r.offset(dr.x, dr.y));

                    let par_r = rect(slider_r.right() + 10.0, y, 76.0, 26.0);
                    p.fill(par_r, 13.0, if board.background.parallax { pal.accent.alpha(0.35) } else { pal.track });
                    p.text(
                        if board.background.parallax { "Parallax" } else { "Static" },
                        par_r,
                        TextStyle { size: 11.0, weight: 600, align: Align::Center, color: pal.text, wrap: false },
                    );
                    local_hits.push(HitZone { rect: par_r.offset(dr.x, dr.y), action: HitAction::ToggleParallax });
                    y += 38.0;

                    p.text(
                        "Upload Custom Background",
                        rect(pad, y, inner_w, 20.0),
                        TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false },
                    );
                    y += 24.0;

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
                        let by = y + (idx / 2) as f32 * 40.0;
                        let r = rect(bx, by, bw, 33.0);
                        p.fill(r, 10.0, pal.card);
                        p.stroke(r, 10.0, 1.0, pal.line);
                        p.text(
                            label,
                            r,
                            TextStyle { size: 12.0, weight: 600, align: Align::Center, color: pal.text, wrap: false },
                        );
                        local_hits.push(HitZone { rect: r.offset(dr.x, dr.y), action: HitAction::UploadBg(*kind) });
                    }
                    y += 88.0;

                    if !board.custom_backgrounds.is_empty() {
                        p.text(
                            "Your Backgrounds",
                            rect(pad, y, inner_w, 20.0),
                            TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false },
                        );
                        y += 24.0;
                        for cb in board.custom_backgrounds.iter().take(6) {
                            if y + 40.0 > dr.h - 14.0 {
                                break;
                            }
                            let on = board.background.active.custom_id() == Some(cb.id.as_str());
                            let row = rect(pad, y, inner_w - 34.0, 38.0);
                            paint_option_row(p, row, &cb.name, cb.kind.label(), on, &pal);
                            local_hits.push(HitZone {
                                rect: row.offset(dr.x, dr.y),
                                action: HitAction::SelectBg(cb.to_background_kind()),
                            });
                            let del_r = rect(row.right() + 6.0, y + 6.0, 26.0, 26.0);
                            p.circle(del_r.cx(), del_r.cy(), 12.0, pal.bad.alpha(0.25));
                            p.icon('\u{E711}', del_r, 9.5, pal.bad);
                            local_hits.push(HitZone {
                                rect: del_r.offset(dr.x, dr.y),
                                action: HitAction::DeleteCustomBg(cb.id.clone()),
                            });
                            y += 44.0;
                        }
                    }
                }

                DrawerMode::AddApp { scroll, .. } => {
                    let bw = (inner_w - 8.0) * 0.5;
                    let r1 = rect(pad, y, bw, 34.0);
                    p.fill(r1, 10.0, pal.accent.alpha(0.28));
                    p.text("+ Exe / File", r1, TextStyle { size: 12.0, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                    local_hits.push(HitZone { rect: r1.offset(dr.x, dr.y), action: HitAction::AddCustomFile });

                    let r2 = rect(r1.right() + 8.0, y, bw, 34.0);
                    p.fill(r2, 10.0, pal.card);
                    p.stroke(r2, 10.0, 1.0, pal.line);
                    p.text("+ New Page", r2, TextStyle { size: 12.0, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                    local_hits.push(HitZone { rect: r2.offset(dr.x, dr.y), action: HitAction::NewEmptyPage });
                    y += 44.0;

                    p.text(
                        &format!("Installed Windows Apps ({})", catalog.len()),
                        rect(pad, y, inner_w - 64.0, 20.0),
                        TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false },
                    );
                    let up_r = rect(dr.w - pad - 56.0, y - 2.0, 24.0, 22.0);
                    let dn_r = rect(dr.w - pad - 26.0, y - 2.0, 24.0, 22.0);
                    p.fill(up_r, 6.0, pal.track);
                    p.fill(dn_r, 6.0, pal.track);
                    p.icon('\u{E70E}', up_r, 10.0, pal.text);
                    p.icon('\u{E70D}', dn_r, 10.0, pal.text);
                    local_hits.push(HitZone { rect: up_r.offset(dr.x, dr.y), action: HitAction::ScrollAddList(-6) });
                    local_hits.push(HitZone { rect: dn_r.offset(dr.x, dr.y), action: HitAction::ScrollAddList(6) });
                    y += 26.0;

                    let row_h = 44.0;
                    let max_rows = ((dr.h - y - 16.0) / (row_h + 4.0)).floor().max(1.0) as usize;
                    for (offset, app) in catalog.iter().skip(*scroll).take(max_rows).enumerate() {
                        let cat_idx = *scroll + offset;
                        let row = rect(pad, y, inner_w, row_h);
                        p.fill(row, 10.0, pal.card);
                        let slot = Slot::App(app.clone());
                        paint_slot_icon_only(p, &slot, rect(row.x + 8.0, row.y + 7.0, 30.0, 30.0), icons, &pal);
                        p.text(
                            &app.name,
                            rect(row.x + 48.0, row.y, row.w - 86.0, row.h),
                            TextStyle { size: 12.5, weight: 500, align: Align::Left, color: pal.text, wrap: false },
                        );
                        p.icon('\u{E710}', rect(row.right() - 32.0, row.y, 24.0, row.h), 12.0, pal.accent);
                        local_hits.push(HitZone {
                            rect: row.offset(dr.x, dr.y),
                            action: HitAction::AddCatalogApp(cat_idx),
                        });
                        y += row_h + 4.0;
                    }
                }

                DrawerMode::Settings => {
                    p.text("Global Hotkey", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    let bw = (inner_w - 8.0) * 0.5;
                    for (i, hk) in HotkeySpec::presets().iter().enumerate() {
                        let on = board.settings.hotkey == *hk;
                        let r = rect(pad + (i % 2) as f32 * (bw + 8.0), y + (i / 2) as f32 * 34.0, bw, 28.0);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(&format_hotkey(*hk), r, TextStyle { size: 11.5, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                        local_hits.push(HitZone { rect: r.offset(dr.x, dr.y), action: HitAction::SetHotkey(*hk) });
                    }
                    y += 146.0;

                    p.text("Grid Layout", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    let grids = [(5usize, 4usize), (6, 4), (7, 4), (7, 5), (8, 5)];
                    let gw = (inner_w - 16.0) / 5.0;
                    for (i, (c, r)) in grids.iter().enumerate() {
                        let on = board.settings.cols == *c && board.settings.rows == *r;
                        let br = rect(pad + i as f32 * (gw + 4.0), y, gw, 30.0);
                        p.fill(br, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(&format!("{c}×{r}"), br, TextStyle { size: 11.5, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                        local_hits.push(HitZone { rect: br.offset(dr.x, dr.y), action: HitAction::SetGrid(*c, *r) });
                    }
                    y += 42.0;

                    p.text("Animation Style & Speed", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    let sw = (inner_w - 6.0) * 0.5;
                    for (i, (st, lbl)) in [(MotionStylePref::Springy, "Springy"), (MotionStylePref::Calm, "Calm")].iter().enumerate() {
                        let on = board.settings.motion_style == *st;
                        let r = rect(pad + i as f32 * (sw + 6.0), y, sw, 30.0);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(lbl, r, TextStyle { size: 12.0, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                        local_hits.push(HitZone { rect: r.offset(dr.x, dr.y), action: HitAction::SetMotionStyle(*st) });
                    }
                    y += 38.0;
                    let spw = (inner_w - 12.0) / 3.0;
                    for (i, (sp, lbl)) in [(MotionSpeedPref::Relaxed, "Relaxed"), (MotionSpeedPref::Normal, "Normal"), (MotionSpeedPref::Snappy, "Snappy")].iter().enumerate() {
                        let on = board.settings.motion_speed == *sp;
                        let r = rect(pad + i as f32 * (spw + 6.0), y, spw, 28.0);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(lbl, r, TextStyle { size: 11.5, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                        local_hits.push(HitZone { rect: r.offset(dr.x, dr.y), action: HitAction::SetMotionSpeed(*sp) });
                    }
                    y += 40.0;

                    p.text("Theme", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    for (i, (tm, lbl)) in [(ThemeMode::System, "System"), (ThemeMode::Dark, "Dark"), (ThemeMode::Light, "Light")].iter().enumerate() {
                        let on = board.settings.theme == *tm;
                        let r = rect(pad + i as f32 * (spw + 6.0), y, spw, 28.0);
                        p.fill(r, 8.0, if on { pal.accent.alpha(0.38) } else { pal.card });
                        p.text(lbl, r, TextStyle { size: 11.5, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                        local_hits.push(HitZone { rect: r.offset(dr.x, dr.y), action: HitAction::SetTheme(*tm) });
                    }
                    y += 44.0;

                    let t1 = rect(pad, y, inner_w, 40.0);
                    paint_option_row(p, t1, "Close on App Launch", "Auto-hide after starting an app", board.settings.close_on_launch, &pal);
                    local_hits.push(HitZone { rect: t1.offset(dr.x, dr.y), action: HitAction::ToggleCloseOnLaunch });
                    y += 46.0;

                    let t2 = rect(pad, y, inner_w, 40.0);
                    paint_option_row(p, t2, "Launch at Windows Startup", "Run silently in system tray", startup, &pal);
                    local_hits.push(HitZone { rect: t2.offset(dr.x, dr.y), action: HitAction::ToggleStartup });
                }

                DrawerMode::EditItem { name, target_summary, .. } => {
                    p.text("Display Name", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    let field = rect(pad, y, inner_w, 40.0);
                    p.fill(field, 10.0, pal.well);
                    p.stroke(field, 10.0, 1.2, pal.accent.alpha(0.8));
                    p.text(name, field.inset(12.0, 0.0), TextStyle { size: 14.0, weight: 500, align: Align::Left, color: pal.text, wrap: false });
                    local_hits.push(HitZone { rect: field.offset(dr.x, dr.y), action: HitAction::FocusItemName });
                    let tw = p.measure(name, 14.0, 500);
                    caret_pos = Some(rect(dr.x + field.x + 12.0 + tw + 1.0, dr.y + field.y + 10.0, 2.0, 20.0));
                    y += 54.0;

                    p.text("Target", rect(pad, y, inner_w, 20.0), TextStyle { size: 11.5, weight: 600, align: Align::Left, color: pal.dim, wrap: false });
                    y += 24.0;
                    let tr = rect(pad, y, inner_w, 54.0);
                    p.fill(tr, 10.0, pal.card);
                    p.text(target_summary, tr.inset(10.0, 6.0), TextStyle { size: 11.0, weight: 400, align: Align::Left, color: pal.dim, wrap: true });
                    y += 68.0;

                    let pick_r = rect(pad, y, inner_w, 36.0);
                    p.fill(pick_r, 10.0, pal.card);
                    p.stroke(pick_r, 10.0, 1.0, pal.line);
                    p.text("Choose Custom Icon (.png / .ico)", pick_r, TextStyle { size: 12.5, weight: 600, align: Align::Center, color: pal.text, wrap: false });
                    local_hits.push(HitZone { rect: pick_r.offset(dr.x, dr.y), action: HitAction::PickCustomIcon });
                    y += 50.0;

                    let bw = (inner_w - 10.0) * 0.5;
                    let save_r = rect(pad, y, bw, 38.0);
                    p.fill(save_r, 10.0, pal.accent);
                    p.text("Save Changes", save_r, TextStyle { size: 13.0, weight: 600, align: Align::Center, color: pal.on_accent, wrap: false });
                    local_hits.push(HitZone { rect: save_r.offset(dr.x, dr.y), action: HitAction::SaveItemEdit });

                    let del_r = rect(save_r.right() + 10.0, y, bw, 38.0);
                    p.fill(del_r, 10.0, pal.bad.alpha(0.28));
                    p.text("Remove Entry", del_r, TextStyle { size: 13.0, weight: 600, align: Align::Center, color: pal.bad, wrap: false });
                    local_hits.push(HitZone { rect: del_r.offset(dr.x, dr.y), action: HitAction::DeleteEditingItem });
                }
            }
        });

        self.hits.extend(local_hits);
        self.dim_slider_rect = local_slider;
        if let Some(cr) = caret_pos {
            let _ = self.drawer_caret.visual.SetIsVisible(true);
            let _ = self.drawer_caret.place(cr.scale(k));
        }
    }

    fn sync_menu(&mut self, menu: Option<&ContextMenuState>, motion: Motion) {
        let Some(m) = menu else {
            let _ = self.menu_glass.pop_out(Duration::from_millis(100));
            return;
        };
        let k = self.scale;
        let pal = self.pal;
        let w = 210.0f32;
        let row_h = 34.0f32;
        let h = m.items.len() as f32 * row_h + 12.0;
        let x = m.origin_dip.0.min(self.layout.screen_w - w - 12.0).max(12.0);
        let y = m.origin_dip.1.min(self.layout.screen_h - h - 12.0).max(12.0);
        let mr = rect(x, y, w, h);

        let _ = self.menu_glass.move_to(Shape { rect: mr.scale(k), radius: 14.0 * k }, None);
        let _ = self.menu_glass.pop_in((m.origin_dip.0 * k, m.origin_dip.1 * k), motion.popover());
        let _ = self.menu_layer.visual.SetOffset(Vector3 { X: x * k, Y: y * k, Z: 0.0 });

        let mut local_hits = Vec::new();
        let _ = self.menu_layer.paint(w, h, k, |p| {
            for (i, (label, cmd, destructive)) in m.items.iter().enumerate() {
                let row = rect(6.0, 6.0 + i as f32 * row_h, w - 12.0, row_h);
                let col = if *destructive { pal.bad } else { pal.text };
                p.text(
                    label,
                    row.inset(12.0, 0.0),
                    TextStyle { size: 12.5, weight: 500, align: Align::Left, color: col, wrap: false },
                );
                local_hits.push(HitZone {
                    rect: row.offset(x, y),
                    action: HitAction::ContextAction(*cmd),
                });
            }
        });
        self.hits.extend(local_hits);
    }

}

fn paint_slot_icon_only(p: &mut Painter, slot: &Slot, r: Rect, icons: &mut IconStore, pal: &Palette) {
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
                    TextStyle { size: r.h * 0.44, weight: 700, align: Align::Center, color: Color::WHITE, wrap: false },
                );
            }
        }
        Slot::Folder(folder) => {
            // Frosted iOS-style folder tile with 3×3 mini app icons inside.
            p.fill(r, radius, if pal.dark { Color::WHITE.alpha(0.18) } else { Color::BLACK.alpha(0.12) });
            p.stroke(r, radius, 1.0, Color::WHITE.alpha(0.26));
            let pad = r.w * 0.13;
            let gap = r.w * 0.06;
            let mini = (r.w - pad * 2.0 - gap * 2.0) / 3.0;
            for (i, item) in folder.items.iter().take(9).enumerate() {
                let col = (i % 3) as f32;
                let row = (i / 3) as f32;
                let mr = rect(r.x + pad + col * (mini + gap), r.y + pad + row * (mini + gap), mini, mini);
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

fn paint_label_with_shadow(p: &mut Painter, text: &str, r: Rect, size: f32, color: Color) {
    // Subtle dark drop shadow keeps icon labels crisp over bright shaders or wallpapers.
    p.text(
        text,
        r.offset(0.0, 1.0),
        TextStyle { size, weight: 500, align: Align::Center, color: Color::BLACK.alpha(0.55), wrap: false },
    );
    p.text(
        text,
        r,
        TextStyle { size, weight: 500, align: Align::Center, color, wrap: false },
    );
}

fn paint_delete_badge(p: &mut Painter, cx: f32, cy: f32, bad: Color) {
    p.circle(cx + 6.0, cy + 6.0, 10.0, bad);
    p.fill(rect(cx + 1.0, cy + 4.8, 10.0, 2.4), 1.2, Color::WHITE);
}

fn paint_option_row(p: &mut Painter, r: Rect, title: &str, subtitle: &str, active: bool, pal: &Palette) {
    p.fill(r, 11.0, if active { pal.accent.alpha(0.28) } else { pal.card });
    p.stroke(r, 11.0, 1.0, if active { pal.accent.alpha(0.75) } else { pal.line });
    p.text(
        title,
        rect(r.x + 12.0, r.y + 4.0, r.w - 46.0, 19.0),
        TextStyle { size: 12.5, weight: 600, align: Align::Left, color: pal.text, wrap: false },
    );
    p.text(
        subtitle,
        rect(r.x + 12.0, r.y + 22.0, r.w - 46.0, 16.0),
        TextStyle { size: 10.5, weight: 400, align: Align::Left, color: pal.dim, wrap: false },
    );
    if active {
        p.icon('\u{E73E}', rect(r.right() - 32.0, r.y, 24.0, r.h), 13.0, pal.accent);
    }
}
