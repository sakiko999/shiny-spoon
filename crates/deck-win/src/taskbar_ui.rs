//! Floating transparent-glass Taskbar renderer powered by `smooth-compose`.
//! Renders two floating glass islands (Main App Island + Right System/Control Island),
//! hover tooltips, overflow popover, right-click glass context menus, `Lens` hover
//! magnification, `hop`/`dip`/`bloom` feedback, `Carrier` fullscreen hide/emerge, and
//! `Held` drag-to-reorder for pinned icons.

use crate::icons::{monogram_colors, IconStore};
use crate::win_util::{hwnd, MonitorInfo};
use deck_core::layout::Typography;
use deck_core::taskbar::{
    clock_font_sizes, compute_taskbar_layout, context_menu_rect, hit_test_taskbar,
    input_regions_dip, tooltip_rect, ClockMetrics, RunIndicator, SystemButton, TaskbarEntry,
    TaskbarHit, TaskbarLayout, TaskbarMenuCmd, TaskbarMenuItem, TASKBAR_OUTER_MARGIN,
};
use smooth_compose::glass::scale;
use smooth_compose::parts::{glide, Frame, Lens};
use smooth_compose::play::{bloom, dip, hop, Away, Carrier, Held};
use smooth_compose::{
    Align, Backdrop, Bitmap, Gfx, Glass, GlassStyle, Layer, Painter, Shape, TextStyle,
};
use smooth_motion::{Motion, Spring};
use smooth_shapes::color::{Color, Palette};
use smooth_shapes::{rect, Rect};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{ContainerVisual, Visual};
use windows_numerics::{Vector2, Vector3};

const LENS_REACH_DIP: f32 = 112.0;
const LENS_MAX_SCALE: f32 = 1.32;
const ICON_OVERSAMPLE: f32 = 1.35;
pub const HOME_KEY: &str = "__smoothdeck_home__";

#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarRenderState {
    pub date_short: String,
    pub date_long: String,
    pub time_str: String,
    pub clock_template_date: String,
    pub clock_template_time: String,
    pub text_scale: f32,
    pub magnify: bool,
    pub desktop_focused: bool,
    pub edit_mode: bool,
    pub bg_studio_open: bool,
    pub settings_open: bool,
}

impl Default for TaskbarRenderState {
    fn default() -> Self {
        Self {
            date_short: "Mon 1".into(),
            date_long: "Monday, January 1".into(),
            time_str: "12:00".into(),
            clock_template_date: "Wed 28".into(),
            clock_template_time: "88:88 PM".into(),
            text_scale: 1.0,
            magnify: true,
            desktop_focused: false,
            edit_mode: false,
            bg_studio_open: false,
            settings_open: false,
        }
    }
}

fn snap_dip(v: f32, k: f32) -> f32 {
    (v * k).round() / k
}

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

/// 2-visual icon wrapper:
/// - `outer` lives in `main_glass.above`, glides horizontally (`parts::glide`) and receives `Lens::attach`.
/// - `inner` lives inside `outer` and receives `play::hop`, `play::dip`, and press squash so they NEVER
///   overwrite `Lens`'s `Scale` ExpressionAnimation.
/// - `layer` is painted at `scale * ICON_OVERSAMPLE` with `stretch()` for razor-sharp magnification.
struct TaskbarIconVisual {
    outer: ContainerVisual,
    inner: ContainerVisual,
    layer: Layer,
    size_dip: (f32, f32),
    scale: f32,
    pos_px: (f32, f32),
    lens_attached: bool,
    lens_scale_k: f32,
    paint_sig: u64,
}

impl TaskbarIconVisual {
    fn new(gfx: &Rc<Gfx>, w_dip: f32, h_dip: f32, scale: f32) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let outer = c.CreateContainerVisual()?;
        let inner = c.CreateContainerVisual()?;
        let layer = gfx.layer()?;

        inner.Children()?.InsertAtTop(&layer.visual)?;
        outer.Children()?.InsertAtTop(&inner)?;

        let mut iv = Self {
            outer,
            inner,
            layer,
            size_dip: (0.0, 0.0),
            scale: 0.0,
            pos_px: (f32::MIN, f32::MIN),
            lens_attached: false,
            lens_scale_k: 0.0,
            paint_sig: 0,
        };
        iv.resize(w_dip, h_dip, scale);
        Ok(iv)
    }

    fn resize(&mut self, w_dip: f32, h_dip: f32, k: f32) {
        if (self.size_dip.0 - w_dip).abs() < 0.2
            && (self.size_dip.1 - h_dip).abs() < 0.2
            && (self.scale - k).abs() < 0.001
        {
            return;
        }
        self.size_dip = (w_dip, h_dip);
        self.scale = k;
        self.paint_sig = 0;
        let (pw, ph) = ((w_dip * k).round().max(1.0), (h_dip * k).round().max(1.0));
        let cp = Vector3 {
            X: pw * 0.5,
            Y: ph * 0.88,
            Z: 0.0,
        };
        let _ = self.outer.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.outer.SetCenterPoint(cp);
        let _ = self.inner.SetSize(Vector2 { X: pw, Y: ph });
        let _ = self.inner.SetCenterPoint(cp);
    }

    fn sync_lens(&mut self, lens: &Lens, enabled: bool) {
        if enabled {
            if !self.lens_attached || (self.lens_scale_k - self.scale).abs() > 0.001 {
                if let Ok(v) = self.outer.cast::<Visual>() {
                    if lens
                        .attach(&v, LENS_REACH_DIP * self.scale, LENS_MAX_SCALE)
                        .is_ok()
                    {
                        self.lens_attached = true;
                        self.lens_scale_k = self.scale;
                    }
                }
            }
        } else if self.lens_attached {
            self.lens_attached = false;
            self.lens_scale_k = 0.0;
            let _ = scale(&self.outer, None, 1.0, None, Duration::ZERO);
        }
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
            let _ = glide(&self.outer, rx, ry, None);
        } else {
            let _ = glide(&self.outer, rx, ry, spring);
        }
    }

    fn paint_supersampled(&self, draw: impl FnOnce(&mut Painter)) {
        let (w_dip, h_dip) = self.size_dip;
        let k = self.scale;
        let (pw, ph) = ((w_dip * k).round().max(1.0), (h_dip * k).round().max(1.0));
        if self
            .layer
            .paint(w_dip, h_dip, k * ICON_OVERSAMPLE, draw)
            .is_ok()
        {
            let _ = self.layer.stretch();
            let _ = self.layer.visual.SetSize(Vector2 { X: pw, Y: ph });
        }
    }

    fn set_pressed(&self, down: bool, spring: Option<Spring>) {
        let _ = scale(
            &self.inner,
            None,
            if down { 0.88 } else { 1.0 },
            spring,
            Duration::ZERO,
        );
    }

    fn trigger_hop(&self, height_dip: f32, motion: Motion) {
        if let Ok(v) = self.inner.cast::<Visual>() {
            let _ = hop(&v, height_dip * self.scale, motion.hop());
        }
    }

    fn trigger_dip(&self, depth_dip: f32, motion: Motion) {
        if let Ok(v) = self.inner.cast::<Visual>() {
            let _ = dip(&v, depth_dip * self.scale, motion.bounce());
        }
    }
}

struct OpenMenuState {
    rect_dip: Rect,
    row_h_dip: f32,
    items: Vec<TaskbarMenuItem>,
    hovered_idx: Option<usize>,
}

struct OpenOverflowState {
    rect_dip: Rect,
    row_h_dip: f32,
    keys: Vec<String>,
    hovered_idx: Option<usize>,
    paint_sig: u64,
}

pub struct TaskbarUi {
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    monitor: MonitorInfo,
    ui_scale: f32,
    text_scale: f32,
    /// Physical pixels per DIP = `monitor.scale * ui_scale`.
    scale: f32,
    pal_bar: Palette,
    pal_pop: Palette,
    style_bar: GlassStyle,
    style_pop: GlassStyle,

    // Island 1: Main App Island (centered)
    main_carrier: Carrier,
    main_glass: TrackedGlass,
    main_chrome_layer: Layer,
    main_chrome_sig: u64,
    main_bloom_layer: ContainerVisual,
    lens: Lens,
    lens_active: bool,
    home_slot: TaskbarIconVisual,
    app_slots: HashMap<String, TaskbarIconVisual>,

    // Island 2: Right System / Control Island
    right_carrier: Carrier,
    right_glass: TrackedGlass,
    right_hover: Frame,
    right_layer: Layer,
    right_sig: u64,
    right_bloom_layer: ContainerVisual,

    // Floating Hover Tooltip (click-through)
    tooltip_glass: TrackedGlass,
    tooltip_layer: Layer,
    tooltip_sig: u64,

    // Floating Overflow Popover (+N hidden running apps)
    overflow_glass: TrackedGlass,
    overflow_hover: Frame,
    overflow_layer: Layer,
    overflow_state: Option<OpenOverflowState>,

    // Floating Right-Click Context Menu
    menu_glass: TrackedGlass,
    menu_hover: Frame,
    menu_layer: Layer,
    menu_state: Option<OpenMenuState>,

    // Pinned-item drag reorder + ephemeral click blooms
    drag_layer: ContainerVisual,
    held: Option<Held>,
    dragging_key: Option<String>,
    blooms: Vec<(ContainerVisual, ContainerVisual, Instant)>,

    layout: TaskbarLayout,
    pressed_key: Option<String>,
    pressed_sys: bool,
    fullscreen_hidden: bool,
    magnify_enabled: bool,
    last_hovered_right: Option<SystemButton>,
}

impl TaskbarUi {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        gfx: Rc<Gfx>,
        show_hwnd: isize,
        monitor: MonitorInfo,
        ui_scale: f32,
        text_scale: f32,
        dark: bool,
        accent: Color,
        transparency: bool,
    ) -> windows::core::Result<Self> {
        let c = &gfx.compositor;
        let target = unsafe {
            c.cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd(show_hwnd), false)?
        };
        let root = c.CreateContainerVisual()?;
        let (pw, ph) = (monitor.w as f32, monitor.h as f32);
        root.SetSize(Vector2 { X: pw, Y: ph })?;
        target.SetRoot(&root)?;

        let scale = (monitor.scale * ui_scale).clamp(0.75, 4.5);
        let pal_bar = make_bar_palette(dark, accent);
        let pal_pop = make_popover_palette(dark, accent);
        let style_bar =
            make_glass_style(&gfx, transparency, scale, if dark { 0.48 } else { 0.26 })?;
        let style_pop =
            make_glass_style(&gfx, transparency, scale, if dark { 0.56 } else { 0.34 })?;

        let (dw, dh) = monitor.dip_size_with_ui(ui_scale);
        let init_clock = ClockMetrics::estimated(text_scale, 6, 8);
        let layout = compute_taskbar_layout(dw, dh, text_scale, &[], init_clock);

        // Main App Island (anchor center-bottom so width changes expand symmetrically).
        let main_g = Glass::new(&gfx, (pw, ph))?;
        main_g.set_anchor(0.5, 1.0)?;
        main_g.style(&style_bar, &pal_bar)?;
        let main_chrome_layer = gfx.layer()?;
        let main_bloom_layer = c.CreateContainerVisual()?;
        main_bloom_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        main_g
            .content
            .Children()?
            .InsertAtTop(&main_chrome_layer.visual)?;
        main_g.content.Children()?.InsertAtTop(&main_bloom_layer)?;
        let main_carrier = Carrier::new(&gfx, &main_g)?;
        root.Children()?.InsertAtTop(&main_carrier.visual)?;

        let lens = Lens::new(&gfx)?;
        let home_slot = TaskbarIconVisual::new(&gfx, layout.home_btn.w, layout.home_btn.h, scale)?;
        main_g.above.Children()?.InsertAtTop(&home_slot.outer)?;
        let main_glass = TrackedGlass::new(main_g);

        // Right System / Control Island (anchor right-bottom so clock changes grow leftward).
        let right_g = Glass::new(&gfx, (pw, ph))?;
        right_g.set_anchor(1.0, 1.0)?;
        right_g.style(&style_bar, &pal_bar)?;
        let right_hover = Frame::new(&gfx, (pw, ph), 0.0, pal_bar.glow)?;
        let right_layer = gfx.layer()?;
        let right_bloom_layer = c.CreateContainerVisual()?;
        right_bloom_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        right_g
            .content
            .Children()?
            .InsertAtTop(&right_hover.visual)?;
        right_g
            .content
            .Children()?
            .InsertAtTop(&right_layer.visual)?;
        right_g
            .content
            .Children()?
            .InsertAtTop(&right_bloom_layer)?;
        let right_carrier = Carrier::new(&gfx, &right_g)?;
        root.Children()?.InsertAtTop(&right_carrier.visual)?;
        let right_glass = TrackedGlass::new(right_g);

        // Floating Tooltip (Glass::over BEFORE style so it frosts underlying taskbar glass).
        let tip_g = Glass::new(&gfx, (pw, ph))?;
        tip_g.set_anchor(0.5, 1.0)?;
        tip_g.over()?;
        tip_g.style(&style_pop, &pal_pop)?;
        let tooltip_layer = gfx.layer()?;
        tip_g
            .content
            .Children()?
            .InsertAtTop(&tooltip_layer.visual)?;
        root.Children()?.InsertAtTop(&tip_g.root)?;
        let tooltip_glass = TrackedGlass::new(tip_g);

        // Floating Overflow Popover
        let ov_g = Glass::new(&gfx, (pw, ph))?;
        ov_g.set_anchor(0.5, 1.0)?;
        ov_g.over()?;
        ov_g.style(&style_pop, &pal_pop)?;
        let overflow_hover = Frame::new(&gfx, (pw, ph), 0.0, pal_pop.glow)?;
        let overflow_layer = gfx.layer()?;
        ov_g.content
            .Children()?
            .InsertAtTop(&overflow_hover.visual)?;
        ov_g.content
            .Children()?
            .InsertAtTop(&overflow_layer.visual)?;
        root.Children()?.InsertAtTop(&ov_g.root)?;
        let overflow_glass = TrackedGlass::new(ov_g);

        // Floating Context Menu
        let menu_g = Glass::new(&gfx, (pw, ph))?;
        menu_g.set_anchor(0.5, 1.0)?;
        menu_g.over()?;
        menu_g.style(&style_pop, &pal_pop)?;
        let menu_hover = Frame::new(&gfx, (pw, ph), 0.0, pal_pop.glow)?;
        let menu_layer = gfx.layer()?;
        menu_g.content.Children()?.InsertAtTop(&menu_hover.visual)?;
        menu_g.content.Children()?.InsertAtTop(&menu_layer.visual)?;
        root.Children()?.InsertAtTop(&menu_g.root)?;
        let menu_glass = TrackedGlass::new(menu_g);

        let drag_layer = c.CreateContainerVisual()?;
        drag_layer.SetSize(Vector2 { X: pw, Y: ph })?;
        root.Children()?.InsertAtTop(&drag_layer)?;

        Ok(Self {
            gfx,
            _target: target,
            root,
            monitor,
            ui_scale,
            text_scale,
            scale,
            pal_bar,
            pal_pop,
            style_bar,
            style_pop,
            main_carrier,
            main_glass,
            main_chrome_layer,
            main_chrome_sig: 0,
            main_bloom_layer,
            lens,
            lens_active: false,
            home_slot,
            app_slots: HashMap::new(),
            right_carrier,
            right_glass,
            right_hover,
            right_layer,
            right_sig: 0,
            right_bloom_layer,
            tooltip_glass,
            tooltip_layer,
            tooltip_sig: 0,
            overflow_glass,
            overflow_hover,
            overflow_layer,
            overflow_state: None,
            menu_glass,
            menu_hover,
            menu_layer,
            menu_state: None,
            drag_layer,
            held: None,
            dragging_key: None,
            blooms: Vec::new(),
            layout,
            pressed_key: None,
            pressed_sys: false,
            fullscreen_hidden: false,
            magnify_enabled: true,
            last_hovered_right: None,
        })
    }

    pub fn layout(&self) -> &TaskbarLayout {
        &self.layout
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn menu_open(&self) -> bool {
        self.menu_state.is_some()
    }

    pub fn overflow_open(&self) -> bool {
        self.overflow_state.is_some()
    }

    pub fn tooltip_visible(&self) -> bool {
        self.tooltip_glass.shown
    }

    #[allow(dead_code)]
    pub fn is_fullscreen_hidden(&self) -> bool {
        self.fullscreen_hidden
    }

    pub fn current_input_regions(&self) -> Vec<(Rect, f32)> {
        if self.fullscreen_hidden {
            return Vec::new();
        }
        input_regions_dip(
            &self.layout,
            self.menu_state.as_ref().map(|m| m.rect_dip),
            self.overflow_state.as_ref().map(|o| o.rect_dip),
        )
    }

    pub fn invalidate_all_paints(&mut self) {
        self.main_chrome_sig = 0;
        self.right_sig = 0;
        self.tooltip_sig = 0;
        if let Some(ref mut ov) = self.overflow_state {
            ov.paint_sig = 0;
        }
        self.home_slot.paint_sig = 0;
        for slot in self.app_slots.values_mut() {
            slot.paint_sig = 0;
        }
        self.main_glass.invalidate();
        self.right_glass.invalidate();
        self.tooltip_glass.invalidate();
        self.overflow_glass.invalidate();
        self.menu_glass.invalidate();
    }

    pub fn refresh_theme(&mut self, dark: bool, accent: Color, transparency: bool) {
        self.pal_bar = make_bar_palette(dark, accent);
        self.pal_pop = make_popover_palette(dark, accent);
        if let Ok(s) = make_glass_style(
            &self.gfx,
            transparency,
            self.scale,
            if dark { 0.48 } else { 0.26 },
        ) {
            self.style_bar = s;
        }
        if let Ok(s) = make_glass_style(
            &self.gfx,
            transparency,
            self.scale,
            if dark { 0.56 } else { 0.34 },
        ) {
            self.style_pop = s;
        }
        let _ = self.main_glass.glass.style(&self.style_bar, &self.pal_bar);
        let _ = self.right_glass.glass.style(&self.style_bar, &self.pal_bar);
        let _ = self
            .tooltip_glass
            .glass
            .style(&self.style_pop, &self.pal_pop);
        let _ = self
            .overflow_glass
            .glass
            .style(&self.style_pop, &self.pal_pop);
        let _ = self.menu_glass.glass.style(&self.style_pop, &self.pal_pop);
        let _ = self.right_hover.color(&self.gfx, self.pal_bar.glow);
        let _ = self.overflow_hover.color(&self.gfx, self.pal_pop.glow);
        let _ = self.menu_hover.color(&self.gfx, self.pal_pop.glow);
        self.invalidate_all_paints();
    }

    pub fn resize(
        &mut self,
        m: MonitorInfo,
        ui_scale: f32,
        text_scale: f32,
        dark: bool,
        accent: Color,
        transparency: bool,
    ) {
        self.monitor = m;
        self.ui_scale = ui_scale;
        self.text_scale = text_scale.clamp(1.0, 2.25);
        self.scale = (m.scale * ui_scale).clamp(0.75, 4.5);
        let (pw, ph) = (m.w as f32, m.h as f32);
        let sz = Vector2 { X: pw, Y: ph };
        let _ = self.root.SetSize(sz);
        let _ = self.main_bloom_layer.SetSize(sz);
        let _ = self.right_bloom_layer.SetSize(sz);
        let _ = self.drag_layer.SetSize(sz);
        let _ = self.right_hover.visual.SetSize(sz);
        let _ = self.overflow_hover.visual.SetSize(sz);
        let _ = self.menu_hover.visual.SetSize(sz);
        for g in [
            &self.main_glass,
            &self.right_glass,
            &self.tooltip_glass,
            &self.overflow_glass,
            &self.menu_glass,
        ] {
            let _ = g.glass.resize_overlay(pw, ph);
        }
        self.refresh_theme(dark, accent, transparency);
    }

    /// Synchronizes both glass islands, running indicators, icons, and clock against current state.
    /// Returns DIP `(rect, radius)` hit regions for `TaskbarWindowPair::set_hit_regions`.
    pub fn sync(
        &mut self,
        entries: &[TaskbarEntry],
        st: &TaskbarRenderState,
        icons: &mut IconStore,
        motion: Motion,
    ) -> Vec<(Rect, f32)> {
        self.gc_fx(Instant::now());
        self.text_scale = st.text_scale.clamp(1.0, 2.25);
        self.magnify_enabled = st.magnify && !motion.reduced;

        let (dw, dh) = self.monitor.dip_size_with_ui(self.ui_scale);
        let clock = self.measure_clock(st);
        self.layout = compute_taskbar_layout(dw, dh, self.text_scale, entries, clock);

        self.sync_main_island(entries, st, icons, motion);
        self.sync_right_island(st, motion);

        if self.overflow_state.is_some() {
            if self.layout.overflow_btn.is_none() || entries.len() <= self.layout.visible_app_count
            {
                self.close_overflow(motion);
            } else {
                self.render_overflow(entries, icons, motion, false);
            }
        }
        self.current_input_regions()
    }

    fn measure_clock(&self, st: &TaskbarRenderState) -> ClockMetrics {
        let (date_font, time_font) = clock_font_sizes(self.text_scale);
        let sh = &self.gfx.shared;
        let date_w = sh
            .measure(&st.date_short, date_font, 550, None)
            .0
            .max(sh.measure(&st.clock_template_date, date_font, 550, None).0)
            .ceil()
            + 2.0;
        let time_w = sh
            .measure(&st.time_str, time_font, 600, None)
            .0
            .max(sh.measure(&st.clock_template_time, time_font, 600, None).0)
            .ceil()
            + 2.0;
        ClockMetrics {
            date_w,
            time_w,
            date_font,
            time_font,
        }
    }

    fn sync_main_island(
        &mut self,
        entries: &[TaskbarEntry],
        st: &TaskbarRenderState,
        icons: &mut IconStore,
        motion: Motion,
    ) {
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal_bar;
        let spring_panel = if self.main_glass.shown {
            motion.panel()
        } else {
            None
        };
        self.main_glass
            .place(l.main_island, l.radius, k, spring_panel);

        // Paint main chrome (dividers, active backing, running dots, +N overflow badge).
        let mp = px(l.main_island, k);
        let _ = self.main_chrome_layer.visual.SetOffset(Vector3 {
            X: mp.x,
            Y: mp.y,
            Z: 0.0,
        });
        let vis = l.visible_app_count.min(entries.len());
        let hidden_count = entries.len().saturating_sub(vis);

        let mut mh = Hasher64::new();
        mh.mix_f32(l.main_island.w);
        mh.mix_f32(l.main_island.h);
        mh.mix_f32(k);
        mh.mix_bool(pal.dark);
        mh.mix_color(pal.accent);
        mh.mix_color(pal.text);
        mh.mix_bool(st.desktop_focused);
        mh.mix_u64(vis as u64);
        mh.mix_u64(hidden_count as u64);
        mh.mix_bool(l.home_divider_x.is_some());
        mh.mix_f32(l.pin_divider_x.unwrap_or(-1.0));
        for e in &entries[..vis] {
            mh.mix_u64(e.indicator() as u64);
            mh.mix_bool(e.is_active);
        }
        let msig = mh.finish();

        if self.main_chrome_sig != msig || self.main_chrome_layer.stale() {
            self.main_chrome_sig = msig;
            let origin_x = l.main_island.x;
            let origin_y = l.main_island.y;
            let bar_h = l.bar_h;
            let home_div = l.home_divider_x;
            let pin_div = l.pin_divider_x;
            let home_local = l.home_btn.offset(-origin_x, -origin_y);
            let slots_local: Vec<(Rect, RunIndicator, bool)> = l
                .app_slots
                .iter()
                .zip(entries.iter())
                .map(|(r, e)| (r.offset(-origin_x, -origin_y), e.indicator(), e.is_active))
                .collect();
            let ov_local = l.overflow_btn.map(|r| r.offset(-origin_x, -origin_y));
            let desk_focused = st.desktop_focused;

            let _ = self
                .main_chrome_layer
                .paint(l.main_island.w, l.main_island.h, k, |p| {
                    // Subtle active halo under Home button when Desktop is focused.
                    if desk_focused {
                        let hr = home_local.center(36.0, (bar_h - 10.0).max(32.0));
                        p.fill(
                            hr,
                            12.0,
                            pal.accent.alpha(if pal.dark { 0.22 } else { 0.18 }),
                        );
                        p.stroke(hr, 12.0, 1.0, pal.accent.alpha(0.36));
                    }

                    // Dividers
                    let div_h = (bar_h * 0.44).round();
                    let div_y = snap_dip((bar_h - div_h) * 0.5, k);
                    if let Some(dx) = home_div {
                        p.fill(
                            rect(snap_dip(dx - origin_x, k), div_y, 1.0, div_h),
                            0.5,
                            pal.line,
                        );
                    }
                    if let Some(dx) = pin_div {
                        p.fill(
                            rect(snap_dip(dx - origin_x, k), div_y, 1.0, div_h),
                            0.5,
                            pal.line,
                        );
                    }

                    // Active slot glass backing + running indicator pills beneath icons
                    for &(sr, indicator, is_active) in &slots_local {
                        if is_active {
                            let bg = sr.center(38.0, (bar_h - 10.0).max(34.0));
                            let fill = if pal.dark {
                                pal.raised.alpha(0.16)
                            } else {
                                Color::WHITE.alpha(0.58)
                            };
                            p.fill(bg, 12.0, fill);
                            p.stroke(
                                bg,
                                12.0,
                                1.0,
                                pal.accent.alpha(if pal.dark { 0.24 } else { 0.30 }),
                            );
                        }

                        let dot = match indicator {
                            RunIndicator::None => None,
                            RunIndicator::Running => Some((5.0f32, 3.2f32, pal.dim)),
                            RunIndicator::RunningMulti => Some((10.0, 3.2, pal.dim)),
                            RunIndicator::Active => Some((18.0, 3.5, pal.accent)),
                            RunIndicator::Flashing => Some((14.0, 3.4, pal.warn)),
                        };
                        if let Some((dw, dh, col)) = dot {
                            let dx = snap_dip(sr.cx() - dw * 0.5, k);
                            let dy = snap_dip(bar_h - 5.8, k);
                            p.fill(rect(dx, dy, dw, dh), dh * 0.5, col);
                        }
                    }

                    // Overflow `+N` button
                    if let Some(ov) = ov_local {
                        let pill = ov.center(32.0, 30.0);
                        p.fill(pill, 10.0, pal.track);
                        p.text(
                            &format!("+{hidden_count}"),
                            pill,
                            TextStyle {
                                size: 11.5,
                                weight: 600,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                    }
                });
        }

        // Home button visual (SmoothDeck 2×2 emblem, participates in Lens!).
        self.home_slot.resize(l.home_btn.w, l.home_btn.h, k);
        self.home_slot.sync_lens(&self.lens, self.magnify_enabled);
        self.home_slot
            .set_pos(l.home_btn.x * k, l.home_btn.y * k, motion.follow());
        let mut hh = Hasher64::new();
        hh.mix_f32(l.home_btn.w);
        hh.mix_f32(l.home_btn.h);
        hh.mix_f32(l.icon_size);
        hh.mix_f32(k);
        hh.mix_bool(pal.dark);
        hh.mix_bool(st.desktop_focused);
        hh.mix_color(pal.accent);
        let hsig = hh.finish();
        if self.home_slot.paint_sig != hsig || self.home_slot.layer.stale() {
            self.home_slot.paint_sig = hsig;
            let icon_sz = l.icon_size;
            let sw = l.home_btn.w;
            let sh = l.home_btn.h;
            let desk_on = st.desktop_focused;
            self.home_slot.paint_supersampled(|p| {
                let ix = snap_dip((sw - icon_sz) * 0.5, k);
                let iy = snap_dip((sh - icon_sz) * 0.5 - 1.0, k);
                paint_home_emblem(p, rect(ix, iy, icon_sz, icon_sz), &pal, desk_on);
            });
        }

        // Visible App Slots (pinned + running deduplicated)
        let mut alive = HashSet::with_capacity(vis);
        for (i, entry) in entries.iter().take(vis).enumerate() {
            let slot_r = l.app_slots[i];
            let key = entry.key.clone();
            alive.insert(key.clone());
            let is_dragged = self.dragging_key.as_deref() == Some(key.as_str());

            let iv = if let Some(existing) = self.app_slots.get_mut(&key) {
                existing
            } else {
                let Ok(created) = TaskbarIconVisual::new(&self.gfx, slot_r.w, slot_r.h, k) else {
                    continue;
                };
                let _ = self
                    .main_glass
                    .glass
                    .above
                    .Children()
                    .and_then(|kids| kids.InsertAtTop(&created.outer));
                self.app_slots.insert(key.clone(), created);
                self.app_slots.get_mut(&key).unwrap()
            };

            iv.resize(slot_r.w, slot_r.h, k);
            iv.sync_lens(&self.lens, self.magnify_enabled);
            iv.set_pos(slot_r.x * k, slot_r.y * k, motion.follow());
            let _ = iv.outer.SetOpacity(if is_dragged { 0.25 } else { 1.0 });

            let fb_hwnd = entry.primary_hwnd();
            let icon_ver =
                icons.icon_version_for_target(&entry.target, entry.icon_path.as_deref(), fb_hwnd);
            let win_count = entry.windows.len();
            let mut ih = Hasher64::new();
            ih.mix_str(&entry.name);
            ih.mix_u64(icon_ver);
            ih.mix_u64(win_count as u64);
            ih.mix_f32(slot_r.w);
            ih.mix_f32(slot_r.h);
            ih.mix_f32(l.icon_size);
            ih.mix_f32(k);
            ih.mix_bool(pal.dark);
            ih.mix_color(pal.accent);
            let isig = ih.finish();

            if iv.paint_sig != isig || iv.layer.stale() {
                iv.paint_sig = isig;
                let bmp = icons.get_for_target(&entry.target, entry.icon_path.as_deref(), fb_hwnd);
                let icon_sz = l.icon_size;
                let sw = slot_r.w;
                let sh = slot_r.h;
                let name = entry.name.clone();
                iv.paint_supersampled(|p| {
                    let ix = snap_dip((sw - icon_sz) * 0.5, k);
                    let iy = snap_dip((sh - icon_sz) * 0.5 - 2.5, k);
                    let ir = rect(ix, iy, icon_sz, icon_sz);
                    paint_app_icon(p, bmp.as_deref(), &name, ir);
                    if win_count > 1 {
                        let badge_txt = if win_count > 9 {
                            "9+".to_string()
                        } else {
                            win_count.to_string()
                        };
                        let bw = if win_count > 9 { 18.0 } else { 14.5 };
                        let bh = 14.5;
                        let br = rect(
                            snap_dip((ir.right() - bw * 0.65).min(sw - bw - 1.0), k),
                            snap_dip((ir.y - 2.0).max(1.0), k),
                            bw,
                            bh,
                        );
                        let bg_col = if pal.dark {
                            Color::from_hsl(224.0, 0.25, 0.14).alpha(0.92)
                        } else {
                            Color::WHITE.alpha(0.94)
                        };
                        p.fill(br, bh * 0.5, bg_col);
                        p.stroke(br, bh * 0.5, 1.0, pal.accent.alpha(0.75));
                        p.text(
                            &badge_txt,
                            br,
                            TextStyle {
                                size: 9.2,
                                weight: 700,
                                align: Align::Center,
                                color: pal.text,
                                wrap: false,
                            },
                        );
                    }
                });
            }
        }

        // Remove closed/overflowed app visuals
        let dead: Vec<String> = self
            .app_slots
            .keys()
            .filter(|id| !alive.contains(*id))
            .cloned()
            .collect();
        for id in dead {
            if let Some(iv) = self.app_slots.remove(&id) {
                let _ = self
                    .main_glass
                    .glass
                    .above
                    .Children()
                    .and_then(|kids| kids.Remove(&iv.outer));
            }
        }
    }

    fn sync_right_island(&mut self, st: &TaskbarRenderState, motion: Motion) {
        let k = self.scale;
        let l = self.layout.clone();
        let pal = self.pal_bar;
        let spring_panel = if self.right_glass.shown {
            motion.panel()
        } else {
            None
        };
        self.right_glass
            .place(l.right_island, l.radius, k, spring_panel);

        let rp = px(l.right_island, k);
        let _ = self.right_layer.visual.SetOffset(Vector3 {
            X: rp.x,
            Y: rp.y,
            Z: 0.0,
        });

        let (date_font, time_font) = clock_font_sizes(self.text_scale);
        let mut rh = Hasher64::new();
        rh.mix_f32(l.right_island.w);
        rh.mix_f32(l.right_island.h);
        rh.mix_f32(k);
        rh.mix_f32(self.text_scale);
        rh.mix_bool(pal.dark);
        rh.mix_color(pal.accent);
        rh.mix_color(pal.text);
        rh.mix_bool(st.edit_mode);
        rh.mix_bool(st.bg_studio_open);
        rh.mix_bool(st.settings_open);
        rh.mix_str(&st.date_short);
        rh.mix_str(&st.time_str);
        let rsig = rh.finish();

        if self.right_sig != rsig || self.right_layer.stale() {
            self.right_sig = rsig;
            let ox = l.right_island.x;
            let oy = l.right_island.y;
            let edit_r = l.edit_btn.offset(-ox, -oy);
            let bg_r = l.bg_btn.offset(-ox, -oy);
            let set_r = l.settings_btn.offset(-ox, -oy);
            let div_x = snap_dip(l.right_divider_x - ox, k);
            let date_r = l.clock_date_rect.offset(-ox, -oy);
            let time_r = l.clock_time_rect.offset(-ox, -oy);
            let desk_r = l.show_desktop_btn.offset(-ox, -oy);
            let bar_h = l.bar_h;
            let edit_on = st.edit_mode;
            let bg_on = st.bg_studio_open;
            let set_on = st.settings_open;
            let date_s = st.date_short.clone();
            let time_s = st.time_str.clone();

            let _ = self
                .right_layer
                .paint(l.right_island.w, l.right_island.h, k, |p| {
                    let paint_quick = |r: Rect, glyph: char, active: bool| {
                        if active {
                            p.fill(r.inset(1.0, 1.0), 11.0, pal.accent.alpha(0.32));
                            p.stroke(r.inset(1.0, 1.0), 11.0, 1.0, pal.accent.alpha(0.55));
                        }
                        let col = if active {
                            pal.text
                        } else {
                            pal.text.alpha(0.90)
                        };
                        p.icon(glyph, r, 15.0, col);
                    };

                    paint_quick(
                        edit_r,
                        if edit_on { '\u{E73E}' } else { '\u{E70F}' },
                        edit_on,
                    );
                    paint_quick(bg_r, '\u{E790}', bg_on);
                    paint_quick(set_r, '\u{E713}', set_on);

                    let div_h = (bar_h * 0.44).round();
                    let div_y = snap_dip((bar_h - div_h) * 0.5, k);
                    p.fill(rect(div_x, div_y, 1.0, div_h), 0.5, pal.line);

                    // Tabular clock + date (pixel-snapped, crisp SemiBold weight)
                    if date_r.w > 4.0 {
                        p.text(
                            &date_s,
                            rect(
                                snap_dip(date_r.x, k),
                                snap_dip(date_r.y, k),
                                date_r.w,
                                date_r.h,
                            ),
                            TextStyle {
                                size: date_font,
                                weight: 550,
                                align: Align::Right,
                                color: pal.dim,
                                wrap: false,
                            },
                        );
                    }
                    p.text(
                        &time_s,
                        rect(
                            snap_dip(time_r.x, k),
                            snap_dip(time_r.y, k),
                            time_r.w,
                            time_r.h,
                        ),
                        TextStyle {
                            size: time_font,
                            weight: 600,
                            align: Align::Left,
                            color: pal.text,
                            wrap: false,
                        },
                    );

                    // Subtle vertical hairline before Show Desktop corner segment
                    let sd_div_x = snap_dip(desk_r.x - 2.0, k);
                    p.fill(rect(sd_div_x, div_y, 1.0, div_h), 0.5, pal.line);
                    p.icon('\u{E7F4}', desk_r, 14.5, pal.dim);
                });
        }
    }

    /// Updates compositor-only hover effects (`Lens::follow`, `Lens::strength`, gliding `Frame`s)
    /// with ZERO Direct2D repaints.
    pub fn on_pointer_move(
        &mut self,
        x_dip: f32,
        y_dip: f32,
        entries: &[TaskbarEntry],
        motion: Motion,
    ) -> Option<TaskbarHit> {
        let k = self.scale;

        // Context menu hover takes top priority when open.
        if let Some(ref mut ms) = self.menu_state {
            if ms.rect_dip.contains(x_dip, y_dip) {
                let idx = ((y_dip - (ms.rect_dip.y + 6.0)) / ms.row_h_dip).floor() as isize;
                let next = (idx >= 0 && (idx as usize) < ms.items.len()).then_some(idx as usize);
                if ms.hovered_idx != next {
                    ms.hovered_idx = next;
                    if let Some(i) = next {
                        let row = rect(
                            ms.rect_dip.x + 6.0,
                            ms.rect_dip.y + 6.0 + i as f32 * ms.row_h_dip,
                            ms.rect_dip.w - 12.0,
                            ms.row_h_dip,
                        );
                        let _ = self.menu_hover.go(
                            px(row, k),
                            8.0 * k,
                            motion.follow(),
                            motion.content_in(),
                        );
                    } else {
                        let _ = self.menu_hover.hide(motion.content_out());
                    }
                }
                self.set_lens_active(false);
                return None;
            } else if ms.hovered_idx.take().is_some() {
                let _ = self.menu_hover.hide(motion.content_out());
            }
        }

        // Overflow popover hover takes second priority when open.
        if let Some(ref mut ov) = self.overflow_state {
            if ov.rect_dip.contains(x_dip, y_dip) {
                let idx = ((y_dip - (ov.rect_dip.y + 6.0)) / ov.row_h_dip).floor() as isize;
                let next = (idx >= 0 && (idx as usize) < ov.keys.len()).then_some(idx as usize);
                if ov.hovered_idx != next {
                    ov.hovered_idx = next;
                    if let Some(i) = next {
                        let row = rect(
                            ov.rect_dip.x + 6.0,
                            ov.rect_dip.y + 6.0 + i as f32 * ov.row_h_dip,
                            ov.rect_dip.w - 12.0,
                            ov.row_h_dip,
                        );
                        let _ = self.overflow_hover.go(
                            px(row, k),
                            8.0 * k,
                            motion.follow(),
                            motion.content_in(),
                        );
                    } else {
                        let _ = self.overflow_hover.hide(motion.content_out());
                    }
                }
                self.set_lens_active(false);
                return None;
            } else if ov.hovered_idx.take().is_some() {
                let _ = self.overflow_hover.hide(motion.content_out());
            }
        }

        let hit = hit_test_taskbar(&self.layout, entries, (x_dip, y_dip));
        let over_main = matches!(
            hit,
            Some(
                TaskbarHit::HomeButton
                    | TaskbarHit::AppSlot { .. }
                    | TaskbarHit::OverflowButton { .. }
                    | TaskbarHit::MainIslandChrome
            )
        );

        if over_main && self.magnify_enabled {
            let _ = self.lens.follow(x_dip * k);
            self.set_lens_active(true);
        } else {
            self.set_lens_active(false);
        }

        let next_sys = match hit {
            Some(TaskbarHit::SystemBtn(btn)) => Some(btn),
            _ => None,
        };
        if self.last_hovered_right != next_sys {
            self.last_hovered_right = next_sys;
            if let Some(btn) = next_sys {
                let r = self.system_button_rect(btn);
                let _ =
                    self.right_hover
                        .go(px(r, k), 11.0 * k, motion.follow(), motion.content_in());
            } else {
                let _ = self.right_hover.hide(motion.content_out());
            }
        }

        hit
    }

    pub fn on_pointer_leave(&mut self, motion: Motion) {
        self.set_lens_active(false);
        self.last_hovered_right = None;
        let _ = self.right_hover.hide(motion.content_out());
        if let Some(ref mut ms) = self.menu_state {
            ms.hovered_idx = None;
            let _ = self.menu_hover.hide(motion.content_out());
        }
        if let Some(ref mut ov) = self.overflow_state {
            ov.hovered_idx = None;
            let _ = self.overflow_hover.hide(motion.content_out());
        }
        self.set_pressed(None, motion);
        self.hide_tooltip(motion);
    }

    fn set_lens_active(&mut self, active: bool) {
        if self.lens_active == active {
            return;
        }
        self.lens_active = active;
        let _ = self.lens.strength(
            if active { 1.0 } else { 0.0 },
            Duration::from_millis(if active { 120 } else { 160 }),
        );
    }

    fn system_button_rect(&self, btn: SystemButton) -> Rect {
        match btn {
            SystemButton::EditDesktop => self.layout.edit_btn,
            SystemButton::BackgroundStudio => self.layout.bg_btn,
            SystemButton::Settings => self.layout.settings_btn,
            SystemButton::Clock => self.layout.clock_btn,
            SystemButton::ShowDesktop => self.layout.show_desktop_btn,
        }
    }

    pub fn set_pressed(&mut self, hit: Option<&TaskbarHit>, motion: Motion) {
        if let Some(old_key) = self.pressed_key.take() {
            if old_key == HOME_KEY {
                self.home_slot.set_pressed(false, motion.feedback());
            } else if let Some(iv) = self.app_slots.get(&old_key) {
                iv.set_pressed(false, motion.feedback());
            }
        }
        if self.pressed_sys {
            self.pressed_sys = false;
            let _ = self.right_hover.squeeze(0.0, motion.feedback());
        }

        match hit {
            Some(TaskbarHit::HomeButton) => {
                self.pressed_key = Some(HOME_KEY.into());
                self.home_slot.set_pressed(true, motion.feedback());
            }
            Some(TaskbarHit::AppSlot { key, .. }) => {
                if let Some(iv) = self.app_slots.get(key) {
                    self.pressed_key = Some(key.clone());
                    iv.set_pressed(true, motion.feedback());
                }
            }
            Some(TaskbarHit::SystemBtn(_)) => {
                self.pressed_sys = true;
                let _ = self
                    .right_hover
                    .squeeze(2.0 * self.scale, motion.feedback());
            }
            _ => {}
        }
    }

    pub fn trigger_home_hop(&self, motion: Motion) {
        self.home_slot.trigger_hop(11.0, motion);
    }

    pub fn trigger_hop(&self, key: &str, motion: Motion) {
        if key == HOME_KEY {
            self.home_slot.trigger_hop(11.0, motion);
        } else if let Some(iv) = self.app_slots.get(key) {
            iv.trigger_hop(13.0, motion);
        }
    }

    pub fn trigger_dip(&self, key: &str, motion: Motion) {
        if key == HOME_KEY {
            self.home_slot.trigger_dip(5.0, motion);
        } else if let Some(iv) = self.app_slots.get(key) {
            iv.trigger_dip(6.0, motion);
        }
    }

    pub fn spawn_bloom(&mut self, main_island: bool, at_dip: (f32, f32), motion: Motion) {
        let d = motion.bloom();
        if d.is_zero() {
            return;
        }
        let k = self.scale;
        let island_r = if main_island {
            self.layout.main_island
        } else {
            self.layout.right_island
        };
        let host = if main_island {
            self.main_bloom_layer.clone()
        } else {
            self.right_bloom_layer.clone()
        };
        if let Ok(v) = bloom(
            &self.gfx,
            px(island_r, k),
            self.layout.radius * k,
            (at_dip.0 * k, at_dip.1 * k),
            self.pal_bar.accent.alpha(0.30),
            d,
        ) {
            let _ = host.Children().and_then(|kids| kids.InsertAtTop(&v));
            self.blooms
                .push((host, v, Instant::now() + d + Duration::from_millis(40)));
        }
    }

    /// Shows or smoothly slides the click-through floating glass tooltip above `hit`.
    pub fn show_tooltip(
        &mut self,
        hit: &TaskbarHit,
        entries: &[TaskbarEntry],
        date_long: &str,
        motion: Motion,
    ) {
        if self.menu_state.is_some() || self.overflow_state.is_some() || self.fullscreen_hidden {
            self.hide_tooltip(motion);
            return;
        }
        let (anchor, title, subtitle): (Rect, String, Option<String>) = match hit {
            TaskbarHit::HomeButton => (
                self.layout.home_btn,
                "SmoothDeck Desktop".into(),
                Some("Middle-click for Search".into()),
            ),
            TaskbarHit::AppSlot { index, .. } => {
                let Some(slot_r) = self.layout.app_slots.get(*index).copied() else {
                    self.hide_tooltip(motion);
                    return;
                };
                let Some(entry) = entries.get(*index) else {
                    self.hide_tooltip(motion);
                    return;
                };
                (slot_r, entry.tooltip_title(), entry.tooltip_subtitle())
            }
            TaskbarHit::OverflowButton { hidden_count } => {
                let Some(ov) = self.layout.overflow_btn else {
                    self.hide_tooltip(motion);
                    return;
                };
                (ov, format!("{hidden_count} more running apps"), None)
            }
            TaskbarHit::SystemBtn(btn) => {
                let r = self.system_button_rect(*btn);
                let label = match btn {
                    SystemButton::EditDesktop => "Edit Desktop Layout".to_string(),
                    SystemButton::BackgroundStudio => "Background Studio".to_string(),
                    SystemButton::Settings => "SmoothDeck Settings".to_string(),
                    SystemButton::Clock => date_long.to_string(),
                    SystemButton::ShowDesktop => "Show Desktop".to_string(),
                };
                (r, label, None)
            }
            TaskbarHit::MainIslandChrome | TaskbarHit::RightIslandChrome => {
                self.hide_tooltip(motion);
                return;
            }
        };

        let k = self.scale;
        let typo = Typography::from_text_scale(self.text_scale);
        let title_sz = typo.taskbar_tooltip_size;
        let sub_sz = (title_sz * 0.85).clamp(10.5, 17.5);
        let max_text_w = (280.0 * self.text_scale.min(1.5)).min(self.layout.screen_w - 64.0);
        let pad_x = 12.0;
        let pad_y = 7.0;

        let title_w = self
            .gfx
            .shared
            .measure(&title, title_sz, 600, None)
            .0
            .ceil();
        let sub_w = subtitle
            .as_deref()
            .map(|s| self.gfx.shared.measure(s, sub_sz, 500, None).0.ceil())
            .unwrap_or(0.0);
        let content_w = title_w.max(sub_w).min(max_text_w) + pad_x * 2.0;
        let title_h = (title_sz * 1.32).ceil();
        let sub_h = if subtitle.is_some() {
            (sub_sz * 1.28).ceil() + 2.0
        } else {
            0.0
        };
        let content_h = pad_y * 2.0 + title_h + sub_h;

        let magnified = self.magnify_enabled
            && matches!(hit, TaskbarHit::HomeButton | TaskbarHit::AppSlot { .. });
        let tr = tooltip_rect(&self.layout, anchor, content_w, content_h, magnified);

        let was_shown = self.tooltip_glass.shown;
        if was_shown {
            self.tooltip_glass.place(tr, 10.0, k, motion.follow());
        } else {
            self.tooltip_glass.jump(tr, 10.0, k);
            let _ = self.tooltip_glass.glass.pop_in(
                (anchor.cx() * k, self.layout.main_island.y * k),
                motion.popover(),
            );
        }

        let tp = px(tr, k);
        let _ = glide(
            &self.tooltip_layer.visual,
            tp.x,
            tp.y,
            if was_shown { motion.follow() } else { None },
        );

        let pal = self.pal_pop;
        let mut th = Hasher64::new();
        th.mix_str(&title);
        th.mix_str(subtitle.as_deref().unwrap_or(""));
        th.mix_f32(tr.w);
        th.mix_f32(tr.h);
        th.mix_f32(k);
        th.mix_f32(title_sz);
        th.mix_bool(pal.dark);
        th.mix_color(pal.text);
        let tsig = th.finish();

        if self.tooltip_sig != tsig || self.tooltip_layer.stale() {
            self.tooltip_sig = tsig;
            let _ = self.tooltip_layer.paint(tr.w, tr.h, k, |p| {
                let inner_w = (tr.w - pad_x * 2.0).max(16.0);
                p.text(
                    &title,
                    rect(snap_dip(pad_x, k), snap_dip(pad_y, k), inner_w, title_h),
                    TextStyle {
                        size: title_sz,
                        weight: 600,
                        align: Align::Left,
                        color: pal.text,
                        wrap: false,
                    },
                );
                if let Some(ref sub) = subtitle {
                    p.text(
                        sub,
                        rect(
                            snap_dip(pad_x, k),
                            snap_dip(pad_y + title_h + 2.0, k),
                            inner_w,
                            (sub_sz * 1.28).ceil(),
                        ),
                        TextStyle {
                            size: sub_sz,
                            weight: 500,
                            align: Align::Left,
                            color: pal.dim,
                            wrap: false,
                        },
                    );
                }
            });
        }
    }

    pub fn hide_tooltip(&mut self, motion: Motion) {
        if self.tooltip_glass.shown {
            self.tooltip_glass
                .pop_out(motion.content_out().max(Duration::from_millis(75)));
            self.tooltip_sig = 0;
        }
    }

    /// Opens the floating glass right-click context menu above `anchor_x_dip` and returns updated input regions.
    pub fn open_menu(
        &mut self,
        anchor_x_dip: f32,
        items: Vec<TaskbarMenuItem>,
        motion: Motion,
    ) -> Vec<(Rect, f32)> {
        self.hide_tooltip(motion);
        self.close_overflow(motion);
        if items.is_empty() {
            return self.close_menu(motion);
        }

        let k = self.scale;
        let typo = Typography::from_text_scale(self.text_scale);
        let font_sz = typo.menu_text_size;
        let row_h = (font_sz * 1.65 + 10.0).ceil().clamp(32.0, 54.0);
        let max_label_w = items
            .iter()
            .map(|it| {
                self.gfx
                    .shared
                    .measure(&it.label, font_sz, 550, None)
                    .0
                    .ceil()
            })
            .fold(0.0f32, f32::max);
        let base_r = context_menu_rect(&self.layout, anchor_x_dip, items.len(), self.text_scale);
        let desired_w = (max_label_w + 46.0).clamp(
            base_r.w,
            (400.0f32).min(self.layout.screen_w - TASKBAR_OUTER_MARGIN * 2.0),
        );
        let mx = (anchor_x_dip - desired_w * 0.5).clamp(
            TASKBAR_OUTER_MARGIN,
            (self.layout.screen_w - TASKBAR_OUTER_MARGIN - desired_w).max(TASKBAR_OUTER_MARGIN),
        );
        let mr = rect(mx.round(), base_r.y, desired_w.ceil(), base_r.h);

        self.menu_glass.jump(mr, 14.0, k);
        let _ = self.menu_glass.glass.pop_in(
            (anchor_x_dip * k, self.layout.main_island.y * k),
            motion.popover(),
        );
        let _ = self.menu_hover.hide(Duration::ZERO);
        let mp = px(mr, k);
        let _ = self.menu_layer.visual.SetOffset(Vector3 {
            X: mp.x,
            Y: mp.y,
            Z: 0.0,
        });

        let pal = self.pal_pop;
        let _ = self.menu_layer.paint(mr.w, mr.h, k, |p| {
            for (i, item) in items.iter().enumerate() {
                let y = snap_dip(6.0 + i as f32 * row_h, k);
                if item.separator_before && i > 0 {
                    p.fill(rect(12.0, y - 0.5, mr.w - 24.0, 1.0), 0.5, pal.line);
                }
                let row = rect(6.0, y, mr.w - 12.0, row_h);
                if item.active_mark {
                    p.circle(row.x + 11.0, row.cy(), 3.2, pal.accent);
                }
                let text_x = if item.active_mark {
                    row.x + 21.0
                } else {
                    row.x + 12.0
                };
                let col = if item.destructive { pal.bad } else { pal.text };
                p.text(
                    &item.label,
                    rect(
                        text_x,
                        row.y,
                        (row.right() - text_x - 10.0).max(20.0),
                        row.h,
                    ),
                    TextStyle {
                        size: font_sz,
                        weight: 550,
                        align: Align::Left,
                        color: col,
                        wrap: false,
                    },
                );
            }
        });

        self.menu_state = Some(OpenMenuState {
            rect_dip: mr,
            row_h_dip: row_h,
            items,
            hovered_idx: None,
        });
        self.current_input_regions()
    }

    pub fn close_menu(&mut self, motion: Motion) -> Vec<(Rect, f32)> {
        if self.menu_state.take().is_some() {
            let _ = self.menu_hover.hide(Duration::ZERO);
            self.menu_glass
                .pop_out(motion.content_out().max(Duration::from_millis(85)));
        }
        self.current_input_regions()
    }

    pub fn hit_menu(&self, pt_dip: (f32, f32)) -> Option<TaskbarMenuCmd> {
        let ms = self.menu_state.as_ref()?;
        if !ms.rect_dip.contains(pt_dip.0, pt_dip.1) {
            return None;
        }
        let idx = ((pt_dip.1 - (ms.rect_dip.y + 6.0)) / ms.row_h_dip).floor() as isize;
        if idx >= 0 && (idx as usize) < ms.items.len() {
            Some(ms.items[idx as usize].cmd.clone())
        } else {
            None
        }
    }

    /// Toggles the floating glass overflow popover listing hidden running apps (`+N`).
    pub fn toggle_overflow(
        &mut self,
        entries: &[TaskbarEntry],
        icons: &mut IconStore,
        motion: Motion,
    ) -> Vec<(Rect, f32)> {
        if self.overflow_state.is_some() {
            return self.close_overflow(motion);
        }
        self.hide_tooltip(motion);
        self.close_menu(motion);
        self.render_overflow(entries, icons, motion, true);
        self.current_input_regions()
    }

    fn render_overflow(
        &mut self,
        entries: &[TaskbarEntry],
        icons: &mut IconStore,
        motion: Motion,
        animate_open: bool,
    ) {
        let Some(ov_btn) = self.layout.overflow_btn else {
            return;
        };
        let hidden: Vec<&TaskbarEntry> =
            entries.iter().skip(self.layout.visible_app_count).collect();
        if hidden.is_empty() {
            return;
        }

        let k = self.scale;
        let typo = Typography::from_text_scale(self.text_scale);
        let font_sz = typo.menu_text_size;
        let row_h = (font_sz * 1.7 + 14.0).ceil().clamp(36.0, 56.0);
        let shown = hidden.len().min(10);
        let w = (264.0 * (1.0 + (typo.text_scale - 1.0) * 0.35))
            .round()
            .clamp(264.0, 380.0)
            .min(self.layout.screen_w - TASKBAR_OUTER_MARGIN * 2.0);
        let h = shown as f32 * row_h + 12.0;
        let x = (ov_btn.cx() - w * 0.5).clamp(
            TASKBAR_OUTER_MARGIN,
            (self.layout.screen_w - TASKBAR_OUTER_MARGIN - w).max(TASKBAR_OUTER_MARGIN),
        );
        let y = (self.layout.main_island.y - 10.0 - h).max(TASKBAR_OUTER_MARGIN);
        let ov_r = rect(x.round(), y.round(), w, h);

        if animate_open {
            self.overflow_glass.jump(ov_r, 14.0, k);
            let _ = self.overflow_glass.glass.pop_in(
                (ov_btn.cx() * k, self.layout.main_island.y * k),
                motion.popover(),
            );
            let _ = self.overflow_hover.hide(Duration::ZERO);
        } else {
            self.overflow_glass.place(ov_r, 14.0, k, motion.follow());
        }
        let op = px(ov_r, k);
        let _ = self.overflow_layer.visual.SetOffset(Vector3 {
            X: op.x,
            Y: op.y,
            Z: 0.0,
        });

        let pal = self.pal_pop;
        let mut keys = Vec::with_capacity(shown);
        let mut oh = Hasher64::new();
        oh.mix_f32(ov_r.w);
        oh.mix_f32(ov_r.h);
        oh.mix_f32(k);
        oh.mix_f32(font_sz);
        oh.mix_bool(pal.dark);
        oh.mix_color(pal.text);
        oh.mix_color(pal.accent);
        for e in hidden.iter().take(shown) {
            keys.push(e.key.clone());
            oh.mix_str(&e.key);
            oh.mix_str(&e.tooltip_title());
            oh.mix_u64(e.indicator() as u64);
            oh.mix_u64(icons.icon_version_for_target(
                &e.target,
                e.icon_path.as_deref(),
                e.primary_hwnd(),
            ));
        }
        let osig = oh.finish();

        let prev_sig = self
            .overflow_state
            .as_ref()
            .map(|s| s.paint_sig)
            .unwrap_or(0);
        let prev_hover = self
            .overflow_state
            .as_ref()
            .and_then(|s| s.hovered_idx)
            .filter(|&idx| idx < keys.len());

        if animate_open || prev_sig != osig || self.overflow_layer.stale() {
            let row_data: Vec<(String, String, Option<Rc<Bitmap>>, RunIndicator)> = hidden
                .iter()
                .take(shown)
                .map(|e| {
                    let bmp =
                        icons.get_for_target(&e.target, e.icon_path.as_deref(), e.primary_hwnd());
                    (e.tooltip_title(), e.name.clone(), bmp, e.indicator())
                })
                .collect();

            let _ = self.overflow_layer.paint(ov_r.w, ov_r.h, k, |p| {
                for (i, (title, name, bmp, ind)) in row_data.iter().enumerate() {
                    let ry = snap_dip(6.0 + i as f32 * row_h, k);
                    let icon_sz = 22.0;
                    let ir = rect(
                        12.0,
                        snap_dip(ry + (row_h - icon_sz) * 0.5, k),
                        icon_sz,
                        icon_sz,
                    );
                    paint_app_icon(p, bmp.as_deref(), name, ir);
                    p.text(
                        title,
                        rect(42.0, ry, (ov_r.w - 64.0).max(24.0), row_h),
                        TextStyle {
                            size: font_sz,
                            weight: 550,
                            align: Align::Left,
                            color: pal.text,
                            wrap: false,
                        },
                    );
                    let dot_col = match ind {
                        RunIndicator::Active => Some(pal.accent),
                        RunIndicator::Flashing => Some(pal.warn),
                        RunIndicator::Running | RunIndicator::RunningMulti => Some(pal.dim),
                        RunIndicator::None => None,
                    };
                    if let Some(c) = dot_col {
                        p.circle(ov_r.w - 16.0, ry + row_h * 0.5, 3.2, c);
                    }
                }
            });
        }

        self.overflow_state = Some(OpenOverflowState {
            rect_dip: ov_r,
            row_h_dip: row_h,
            keys,
            hovered_idx: if animate_open { None } else { prev_hover },
            paint_sig: osig,
        });
    }

    pub fn close_overflow(&mut self, motion: Motion) -> Vec<(Rect, f32)> {
        if self.overflow_state.take().is_some() {
            let _ = self.overflow_hover.hide(Duration::ZERO);
            self.overflow_glass
                .pop_out(motion.content_out().max(Duration::from_millis(85)));
        }
        self.current_input_regions()
    }

    pub fn hit_overflow(&self, pt_dip: (f32, f32)) -> Option<String> {
        let ov = self.overflow_state.as_ref()?;
        if !ov.rect_dip.contains(pt_dip.0, pt_dip.1) {
            return None;
        }
        let idx = ((pt_dip.1 - (ov.rect_dip.y + 6.0)) / ov.row_h_dip).floor() as isize;
        if idx >= 0 && (idx as usize) < ov.keys.len() {
            Some(ov.keys[idx as usize].clone())
        } else {
            None
        }
    }

    /// Starts a velocity-leaning `play::Held` drag visual for reordering a pinned taskbar icon.
    pub fn begin_pin_drag(
        &mut self,
        entry: &TaskbarEntry,
        icons: &mut IconStore,
        cursor_dip: (f32, f32),
        motion: Motion,
    ) {
        self.end_pin_drag(motion);
        self.hide_tooltip(motion);
        let sz = self.layout.icon_size;
        let k = self.scale;
        let px_sz = (sz * k).ceil().max(1.0) as u32;
        let bmp_opt = icons.get_for_target(
            &entry.target,
            entry.icon_path.as_deref(),
            entry.primary_hwnd(),
        );
        let name = entry.name.clone();
        let Ok(bgra) = self.gfx.offscreen(px_sz, px_sz, k, |p| {
            paint_app_icon(p, bmp_opt.as_deref(), &name, rect(0.0, 0.0, sz, sz));
        }) else {
            return;
        };
        let bmp = Bitmap::new(px_sz, px_sz, bgra);
        let half = (sz * k) * 0.5;
        if let Ok(h) = Held::new(
            &self.gfx,
            &bmp,
            (sz * k, sz * k),
            (half, half),
            k,
            motion.bounce(),
        ) {
            let _ = h.at(cursor_dip.0 * k, cursor_dip.1 * k);
            let _ = self
                .drag_layer
                .Children()
                .and_then(|kids| kids.InsertAtTop(&h.root));
            self.held = Some(h);
            self.dragging_key = Some(entry.key.clone());
        }
    }

    /// Moves the dragged pinned icon and returns the target pin index inside `board.dock`.
    pub fn update_pin_drag(
        &mut self,
        cursor_dip: (f32, f32),
        vx_dip: f32,
        pinned_count: usize,
        motion: Motion,
    ) -> Option<usize> {
        let h = self.held.as_ref()?;
        let _ = h.at(cursor_dip.0 * self.scale, cursor_dip.1 * self.scale);
        let lean = (vx_dip * 0.022).clamp(-12.0, 12.0);
        let _ = h.lean(lean, motion.swing());
        if pinned_count == 0 {
            return None;
        }
        let max_pin = pinned_count.min(self.layout.app_slots.len());
        let mut target = max_pin.saturating_sub(1);
        for (i, slot) in self.layout.app_slots.iter().take(max_pin).enumerate() {
            if cursor_dip.0 < slot.cx() {
                target = i;
                break;
            }
        }
        Some(target)
    }

    pub fn end_pin_drag(&mut self, motion: Motion) {
        self.dragging_key = None;
        if let Some(h) = self.held.take() {
            let _ = h.leave(motion.retreat(), Duration::from_millis(110));
            let _ = self
                .drag_layer
                .Children()
                .and_then(|kids| kids.Remove(&h.root));
        }
    }

    /// Slides both islands off-screen when a fullscreen game/video takes the monitor, and back on exit.
    pub fn set_fullscreen_hidden(&mut self, hidden: bool, motion: Motion) {
        if self.fullscreen_hidden == hidden {
            return;
        }
        self.fullscreen_hidden = hidden;
        let away = Away {
            x: 0.0,
            y: (self.layout.bar_h + 26.0) * self.scale,
            scale: 0.92,
        };
        if hidden {
            self.set_lens_active(false);
            self.hide_tooltip(motion);
            let _ = self.close_menu(motion);
            let _ = self.close_overflow(motion);
            let _ =
                self.main_carrier
                    .leave(away, motion.sink(), Duration::ZERO, motion.content_out());
            let _ = self.right_carrier.leave(
                away,
                motion.sink(),
                Duration::from_millis(18),
                motion.content_out(),
            );
        } else {
            let _ = self.main_carrier.enter(
                away,
                motion.emerge(0.85),
                Duration::ZERO,
                motion.content_in(),
            );
            let _ = self.right_carrier.enter(
                away,
                motion.emerge(0.55),
                Duration::from_millis(24),
                motion.content_in(),
            );
        }
    }

    pub fn gc_fx(&mut self, now: Instant) {
        let _ = self.tooltip_glass.glass.tick(now);
        let _ = self.menu_glass.glass.tick(now);
        let _ = self.overflow_glass.glass.tick(now);
        let mut keep = Vec::new();
        for (host, v, end) in self.blooms.drain(..) {
            if now >= end {
                let _ = host.Children().and_then(|kids| kids.Remove(&v));
            } else {
                keep.push((host, v, end));
            }
        }
        self.blooms = keep;
    }

    pub fn has_pending_fx(&self) -> bool {
        !self.blooms.is_empty()
            || self.tooltip_glass.glass.leaving()
            || self.menu_glass.glass.leaving()
            || self.overflow_glass.glass.leaving()
    }
}

fn make_glass_style(
    gfx: &Rc<Gfx>,
    transparency: bool,
    scale: f32,
    shadow_strength: f32,
) -> windows::core::Result<GlassStyle> {
    let backdrop = if transparency {
        Backdrop::Live
    } else {
        Backdrop::Solid
    };
    GlassStyle::new(gfx, backdrop, scale, shadow_strength)
}

fn make_bar_palette(dark: bool, accent: Color) -> Palette {
    let mut p = Palette::new(dark, accent, if dark { 0.62 } else { 0.70 });
    p.rim = Color::WHITE.alpha(if dark { 0.22 } else { 0.85 });
    p
}

fn make_popover_palette(dark: bool, accent: Color) -> Palette {
    let mut p = Palette::new(dark, accent, if dark { 0.80 } else { 0.88 });
    p.rim = Color::WHITE.alpha(if dark { 0.24 } else { 0.88 });
    p
}

fn paint_app_icon(p: &mut Painter, bmp: Option<&Bitmap>, name: &str, r: Rect) {
    if let Some(b) = bmp {
        p.image_fit(b, r, 1.0);
    } else {
        let radius = r.w * 0.24;
        let (c1, c2) = monogram_colors(name);
        p.fill_gradient(r, radius, &[(0.0, c1), (1.0, c2)], false);
        p.stroke(r, radius, 1.0, Color::WHITE.alpha(0.30));
        let letter: String = name.chars().take(1).collect::<String>().to_uppercase();
        p.text(
            &letter,
            r,
            TextStyle {
                size: r.h * 0.45,
                weight: 700,
                align: Align::Center,
                color: Color::WHITE,
                wrap: false,
            },
        );
    }
}

/// Paints SmoothDeck's signature 2×2 glossy jewel emblem inside `r`.
fn paint_home_emblem(p: &mut Painter, r: Rect, pal: &Palette, focused: bool) {
    let radius = r.w * 0.28;
    let plate = if pal.dark {
        Color::from_hsl(224.0, 0.28, 0.14).alpha(0.92)
    } else {
        Color::from_hsl(220.0, 0.24, 0.98).alpha(0.92)
    };
    p.fill(r, radius, plate);
    let rim_col = if focused {
        pal.accent.alpha(0.85)
    } else if pal.dark {
        Color::WHITE.alpha(0.24)
    } else {
        Color::BLACK.alpha(0.14)
    };
    p.stroke(r, radius, if focused { 1.3 } else { 1.0 }, rim_col);

    let pad = r.w * 0.18;
    let gap = r.w * 0.10;
    let tile = (r.w - pad * 2.0 - gap) * 0.5;
    let tile_r = (tile * 0.30).max(2.0);
    let jewels = [
        (0.0, 0.0, 0x4f8cffu32, 0x2563ebu32),
        (1.0, 0.0, 0x22d3eeu32, 0x0891b2u32),
        (0.0, 1.0, 0xa855f7u32, 0x7c3aedu32),
        (1.0, 1.0, 0x34d399u32, 0x059669u32),
    ];
    for (cx, cy, top_hex, bot_hex) in jewels {
        let tr = rect(
            r.x + pad + cx * (tile + gap),
            r.y + pad + cy * (tile + gap),
            tile,
            tile,
        );
        p.fill_gradient(
            tr,
            tile_r,
            &[
                (0.0, smooth_shapes::color::rgb(top_hex)),
                (1.0, smooth_shapes::color::rgb(bot_hex)),
            ],
            false,
        );
    }
}
