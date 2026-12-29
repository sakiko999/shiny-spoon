//! High-DPI, DirectWrite + Direct2D crisp text rendering engine for SmoothDeck.
//!
//! Renders desktop icon labels, folder-card labels, search tiles, and taskbar text
//! onto dedicated `CompositionDrawingSurface` visuals with:
//! - True native DPI (`SetDpi(96.0 * scale, 96.0 * scale)`) + pure translation matrix
//!   so DirectWrite grid-fitting and pixel-snapped baselines remain sharp at all DPIs.
//! - Custom `IDWriteRenderingParams` (`grayscaleEnhancedContrast = 1.0`,
//!   `NATURAL_SYMMETRIC`, `GRID_FIT_MODE_ENABLED`) for crisp grayscale AA on transparent layers.
//! - 3-tier Windows 11 optical font stack (`Segoe UI Variable Small` / `Text` / `Display`)
//!   with graceful fallback to `Segoe UI` on older systems.
//! - Exact N-line wrapping with surrogate-safe UTF-16 binary-searched ellipsis (`…`).
//! - Hardware/WARP Direct2D `CLSID_D2D1Shadow` soft optical halos and tight-fitted pills
//!   so labels remain legible across dark shaders, bright wallpapers, and frosted glass.

use deck_core::model::BackgroundKind;
use smooth_compose::{Align, Gfx};
use smooth_shapes::color::{rgb, Color};
use smooth_shapes::{rect, Rect};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::{Error, Interface, Result, BOOL, HSTRING};
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Win32::Foundation::{HMODULE, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_COMPOSITE_MODE_SOURCE_OVER,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1Shadow, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1Image,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT,
    D2D1_PROPERTY_TYPE_VECTOR4, D2D1_ROUNDED_RECT, D2D1_SHADOW_OPTIMIZATION_BALANCED,
    D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION, D2D1_SHADOW_PROP_COLOR,
    D2D1_SHADOW_PROP_OPTIMIZATION, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory2, IDWriteFactory3, IDWriteFontCollection,
    IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextLayout, IDWriteTextLayout2,
    IDWriteTypography, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE,
    DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GRID_FIT_MODE_ENABLED, DWRITE_LINE_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_OPTICAL_ALIGNMENT_NO_SIDE_BEARINGS,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositionGraphicsDeviceInterop, ICompositorInterop,
};
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGraphicsDevice, CompositionStretch,
    CompositionSurfaceBrush, SpriteVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

/// Extra DIP margin reserved around shadowed text surfaces so soft Gaussian halos never clip.
pub const SHADOW_PAD_DIP: f32 = 5.0;

const IDENTITY_MATRIX: Matrix3x2 = Matrix3x2 {
    M11: 1.0,
    M12: 0.0,
    M21: 0.0,
    M22: 1.0,
    M31: 0.0,
    M32: 0.0,
};

/// Snap a DIP scalar to the nearest physical pixel multiple at `scale`.
pub fn snap_dip(v: f32, scale: f32) -> f32 {
    if scale <= 0.0 || !scale.is_finite() {
        return v.round();
    }
    (v * scale).round() / scale
}

/// Snap a DIP rectangle's edges to exact physical pixel boundaries.
#[allow(dead_code)]
pub fn snap_rect(r: Rect, scale: f32) -> Rect {
    if scale <= 0.0 || !scale.is_finite() {
        let x = r.x.round();
        let y = r.y.round();
        return rect(
            x,
            y,
            (r.right().round() - x).max(1.0),
            (r.bottom().round() - y).max(1.0),
        );
    }
    let x = (r.x * scale).round();
    let y = (r.y * scale).round();
    let w = ((r.right() * scale).round() - x).max(1.0);
    let h = ((r.bottom() * scale).round() - y).max(1.0);
    rect(x / scale, y / scale, w / scale, h / scale)
}

/// Visual backdrop contrast strategy for an icon label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LabelTone {
    /// Loose desktop icons & search tiles over shaders, wallpapers, videos, or dark glass:
    /// crisp `#FAFAFC` text + 2-pass dark Gaussian halo + optional subtle hover scrim pill.
    WallpaperLight,
    /// Loose desktop icons over Light-mode `FrostedGlass` / `LiveDesktopBlur`:
    /// crisp `#141418` text + subtle light translucent pill + soft white halo.
    WallpaperDarkOnLight,
    /// Icons inside a dark frosted FolderCard or FolderModal:
    /// crisp `#F6F6F8` text + subtle single-pass dark soft shadow.
    CardDark,
    /// Icons inside a light frosted FolderCard or FolderModal:
    /// crisp `#141418` text + subtle soft white halo (never a black shadow on dark text).
    CardLight,
}

impl LabelTone {
    pub fn default_text_color(self) -> Color {
        match self {
            LabelTone::WallpaperLight => rgb(0xfafafc),
            LabelTone::CardDark => rgb(0xf6f6f8),
            LabelTone::WallpaperDarkOnLight | LabelTone::CardLight => rgb(0x141418),
        }
    }

    pub fn secondary_text_color(self) -> Color {
        match self {
            LabelTone::WallpaperLight => rgb(0xfafafc).alpha(0.80),
            LabelTone::CardDark => rgb(0xf6f6f8).alpha(0.72),
            LabelTone::WallpaperDarkOnLight | LabelTone::CardLight => rgb(0x141418).alpha(0.72),
        }
    }

    /// Select the appropriate tone for icons floating directly over the active background.
    pub fn for_wallpaper(bg: &BackgroundKind, dark: bool) -> Self {
        if !dark
            && matches!(
                bg,
                BackgroundKind::FrostedGlass | BackgroundKind::LiveDesktopBlur
            )
        {
            LabelTone::WallpaperDarkOnLight
        } else {
            // Built-in shaders, custom images/videos/3D, and dark glass always use bright
            // white text + dual-pass dark Gaussian halo regardless of OS light/dark setting.
            LabelTone::WallpaperLight
        }
    }

    /// Select the appropriate tone for icons sitting inside a frosted folder card or modal.
    pub fn for_card(dark: bool) -> Self {
        if dark {
            LabelTone::CardDark
        } else {
            LabelTone::CardLight
        }
    }
}

/// Configuration for painting a single shadowed/haloed label (desktop tile, card tile, modal tile).
#[derive(Clone, Copy, Debug)]
pub struct LabelSpec<'a> {
    pub text: &'a str,
    pub font_size: f32,
    pub line_h: f32,
    pub weight: u16,
    pub max_lines: u8,
    pub align: Align,
    pub tone: LabelTone,
    /// Override foreground color; `None` selects `tone.default_text_color()`.
    pub color: Option<Color>,
    /// Draws/boosts a tightly fitted translucent pill behind the measured text bounds (e.g. hover).
    pub pill_boost: bool,
    /// Vertically centers the rendered text block within the target rect height.
    pub v_center: bool,
}

/// Configuration for painting a two-part search result label (app name + optional folder tag).
#[derive(Clone, Copy, Debug)]
pub struct TwoPartLabelSpec<'a> {
    pub primary: &'a str,
    pub primary_size: f32,
    pub primary_line_h: f32,
    pub secondary: Option<&'a str>,
    pub secondary_size: f32,
    pub secondary_line_h: f32,
    pub weight: u16,
    pub tone: LabelTone,
    pub primary_color: Option<Color>,
    pub secondary_color: Option<Color>,
    pub pill_boost: bool,
}

/// Configuration for painting crisp unshadowed UI text (taskbar clock, date, tooltips).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct PlainTextSpec<'a> {
    pub text: &'a str,
    pub font_size: f32,
    pub line_h: f32,
    pub weight: u16,
    pub max_lines: u8,
    pub align: Align,
    pub v_center: bool,
    pub color: Color,
    pub tabular_figures: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FormatKey {
    size_centi: u32,
    line_h_centi: u32,
    weight: u16,
    align: Align,
    wrap: bool,
    v_center: bool,
}

#[derive(Clone, Copy)]
struct ShadowPass {
    std_dev: f32,
    color: Color,
    offset_x: f32,
    offset_y: f32,
}

#[derive(Clone, Copy)]
struct PillStyle {
    fill: Color,
    stroke: Option<Color>,
}

struct ScratchBitmap {
    w: u32,
    h: u32,
    scale_bits: u32,
    bmp: ID2D1Bitmap1,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WidthKey {
    text: String,
    size_centi: u32,
    line_h_centi: u32,
    weight: u16,
}

/// Process-wide DirectWrite + Direct2D text engine sharing the compositor from `smooth_compose::Gfx`.
pub struct TextEngine {
    gfx: Rc<Gfx>,
    factory: ID2D1Factory1,
    d3d: RefCell<ID3D11Device>,
    d2d: RefCell<ID2D1Device>,
    scratch_dc: RefCell<ID2D1DeviceContext>,
    scratch_bmp: RefCell<Option<ScratchBitmap>>,
    surfaces: CompositionGraphicsDevice,
    dwrite: IDWriteFactory,
    rendering_params: IDWriteRenderingParams,
    tabular: IDWriteTypography,
    small_family: HSTRING,
    text_family: HSTRING,
    display_family: HSTRING,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    #[allow(dead_code)]
    widths: RefCell<HashMap<WidthKey, (f32, f32)>>,
    generation: Cell<u64>,
}

fn create_warp_or_hw_d3d() -> Result<ID3D11Device> {
    unsafe {
        let mut dev = None;
        let mut last = Error::empty();
        for kind in [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] {
            match D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            ) {
                Ok(()) => break,
                Err(e) => last = e,
            }
        }
        dev.ok_or(last)
    }
}

fn has_font_family(dwrite: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut col: Option<IDWriteFontCollection> = None;
        let mut index = 0u32;
        let mut exists = BOOL(0);
        dwrite.GetSystemFontCollection(&mut col, false).is_ok()
            && col.is_some_and(|c| {
                c.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists)
                    .is_ok()
            })
            && exists.as_bool()
    }
}

fn resolve_family(dwrite: &IDWriteFactory, candidates: &[&str]) -> HSTRING {
    for &name in candidates {
        if has_font_family(dwrite, name) {
            return HSTRING::from(name);
        }
    }
    HSTRING::from("Segoe UI")
}

fn create_crisp_rendering_params(dwrite: &IDWriteFactory) -> Result<IDWriteRenderingParams> {
    unsafe {
        if let Ok(f3) = dwrite.cast::<IDWriteFactory3>() {
            if let Ok(p3) = f3.CreateCustomRenderingParams(
                1.8,
                0.5,
                1.0,
                0.0,
                DWRITE_PIXEL_GEOMETRY_FLAT,
                DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
                DWRITE_GRID_FIT_MODE_ENABLED,
            ) {
                if let Ok(base) = p3.cast::<IDWriteRenderingParams>() {
                    return Ok(base);
                }
            }
        }
        if let Ok(f2) = dwrite.cast::<IDWriteFactory2>() {
            if let Ok(p2) = f2.CreateCustomRenderingParams(
                1.8,
                0.5,
                1.0,
                0.0,
                DWRITE_PIXEL_GEOMETRY_FLAT,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_GRID_FIT_MODE_ENABLED,
            ) {
                if let Ok(base) = p2.cast::<IDWriteRenderingParams>() {
                    return Ok(base);
                }
            }
        }
        dwrite.CreateRenderingParams()
    }
}

impl TextEngine {
    /// Create a shared text engine bound to `gfx.compositor` and `gfx.factory`.
    pub fn new(gfx: &Rc<Gfx>) -> Result<Rc<Self>> {
        unsafe {
            let factory = gfx.factory.clone();
            let d3d = create_warp_or_hw_d3d()?;
            let d2d = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
            let scratch_dc = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let surfaces = gfx
                .compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&d2d)?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let rendering_params = create_crisp_rendering_params(&dwrite)?;
            let tabular = dwrite.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;

            let small_family = resolve_family(
                &dwrite,
                &[
                    "Segoe UI Variable Small",
                    "Segoe UI Variable Text",
                    "Segoe UI",
                ],
            );
            let text_family = resolve_family(&dwrite, &["Segoe UI Variable Text", "Segoe UI"]);
            let display_family = resolve_family(
                &dwrite,
                &[
                    "Segoe UI Variable Display",
                    "Segoe UI Variable Text",
                    "Segoe UI",
                ],
            );

            Ok(Rc::new(Self {
                gfx: gfx.clone(),
                factory,
                d3d: RefCell::new(d3d),
                d2d: RefCell::new(d2d),
                scratch_dc: RefCell::new(scratch_dc),
                scratch_bmp: RefCell::new(None),
                surfaces,
                dwrite,
                rendering_params,
                tabular,
                small_family,
                text_family,
                display_family,
                formats: RefCell::new(HashMap::new()),
                widths: RefCell::new(HashMap::new()),
                generation: Cell::new(1),
            }))
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    #[allow(dead_code)]
    pub fn has_family(&self, name: &str) -> bool {
        has_font_family(&self.dwrite, name)
    }

    /// Recreate the WARP/D2D device if a display reset or TDR removed it.
    pub fn recover(&self) -> bool {
        unsafe {
            if self.d3d.borrow().GetDeviceRemovedReason().is_ok() {
                return false;
            }
            let made = (|| -> Result<()> {
                let d3d = create_warp_or_hw_d3d()?;
                let d2d = self.factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
                let scratch_dc = d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
                self.surfaces
                    .cast::<ICompositionGraphicsDeviceInterop>()?
                    .SetRenderingDevice(&d2d)?;
                *self.scratch_bmp.borrow_mut() = None;
                *self.scratch_dc.borrow_mut() = scratch_dc;
                *self.d2d.borrow_mut() = d2d;
                *self.d3d.borrow_mut() = d3d;
                Ok(())
            })();
            if made.is_ok() {
                self.generation.set(self.generation.get() + 1);
            }
            made.is_ok()
        }
    }

    /// Release transient scratch bitmaps and Direct2D caches when idle/hidden.
    pub fn trim(&self) {
        *self.scratch_bmp.borrow_mut() = None;
        unsafe {
            self.d2d.borrow().ClearResources(0);
            if let Ok(dxgi) = self.d3d.borrow().cast::<IDXGIDevice3>() {
                dxgi.Trim();
            }
        }
    }

    /// Create a reusable DirectComposition sprite visual backed by a native-DPI text surface.
    pub fn surface(self: &Rc<Self>) -> Result<TextSurface> {
        let visual = self.gfx.compositor.CreateSpriteVisual()?;
        let brush = self.gfx.compositor.CreateSurfaceBrush()?;
        Ok(TextSurface {
            visual,
            brush,
            engine: self.clone(),
            surface: RefCell::new(None),
            size_px: Cell::new((0, 0)),
            pad_dip: Cell::new(0.0),
            painted: Cell::new(0),
        })
    }

    /// Measure single-line (when `max_w` is `None`) or wrapped `(width, height)` in DIPs.
    #[allow(dead_code)]
    pub fn measure(&self, text: &str, size: f32, weight: u16, max_w: Option<f32>) -> (f32, f32) {
        let line_h = default_line_h(size);
        self.measure_line_h(text, size, line_h, weight, max_w)
    }

    /// Measure `(width, height)` in DIPs with an explicit uniform `line_h`.
    #[allow(dead_code)]
    pub fn measure_line_h(
        &self,
        text: &str,
        size: f32,
        line_h: f32,
        weight: u16,
        max_w: Option<f32>,
    ) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, line_h);
        }
        let size = size.max(6.0);
        let line_h = if line_h > 0.0 {
            line_h
        } else {
            default_line_h(size)
        };
        let cache_key = WidthKey {
            text: text.to_string(),
            size_centi: (size * 100.0).round() as u32,
            line_h_centi: (line_h * 100.0).round() as u32,
            weight,
        };
        if max_w.is_none() {
            if let Some(&cached) = self.widths.borrow().get(&cache_key) {
                return cached;
            }
        }
        let Ok(layout) = self.build_raw_layout(
            &text.encode_utf16().collect::<Vec<_>>(),
            size,
            line_h,
            weight,
            Align::Left,
            max_w.is_some(),
            false,
            max_w.unwrap_or(1e5),
            1e5,
            true,
        ) else {
            return (0.0, line_h);
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
            return (0.0, line_h);
        }
        let out = (metrics.widthIncludingTrailingWhitespace, metrics.height);
        if max_w.is_none() {
            let mut map = self.widths.borrow_mut();
            if map.len() > 2048 {
                map.clear();
            }
            map.insert(cache_key, out);
        }
        out
    }

    fn family_for_size(&self, size: f32) -> &HSTRING {
        if size <= 13.5 {
            &self.small_family
        } else if size < 19.0 {
            &self.text_family
        } else {
            &self.display_family
        }
    }

    fn get_or_create_format(
        &self,
        size: f32,
        line_h: f32,
        weight: u16,
        align: Align,
        wrap: bool,
        v_center: bool,
    ) -> Result<IDWriteTextFormat> {
        let key = FormatKey {
            size_centi: (size * 100.0).round() as u32,
            line_h_centi: (line_h * 100.0).round() as u32,
            weight,
            align,
            wrap,
            v_center,
        };
        if let Some(existing) = self.formats.borrow().get(&key) {
            return Ok(existing.clone());
        }
        unsafe {
            let fam = self.family_for_size(size);
            let empty_locale = HSTRING::new();
            let fmt = self.dwrite.CreateTextFormat(
                fam,
                None,
                DWRITE_FONT_WEIGHT(weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &empty_locale,
            )?;
            fmt.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            fmt.SetParagraphAlignment(if v_center {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            })?;
            fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_EMERGENCY_BREAK
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            let baseline = baseline_for_line_h(size, line_h);
            let _ = fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line_h, baseline);
            if !wrap {
                let sign = self.dwrite.CreateEllipsisTrimmingSign(&fmt)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                fmt.SetTrimming(&trim, &sign)?;
            }
            let mut map = self.formats.borrow_mut();
            if map.len() > 256 {
                map.clear();
            }
            map.insert(key, fmt.clone());
            Ok(fmt)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_raw_layout(
        &self,
        utf16: &[u16],
        size: f32,
        line_h: f32,
        weight: u16,
        align: Align,
        wrap: bool,
        v_center: bool,
        max_w: f32,
        max_h: f32,
        tabular_figures: bool,
    ) -> Result<IDWriteTextLayout> {
        let fmt = self.get_or_create_format(size, line_h, weight, align, wrap, v_center)?;
        unsafe {
            let layout =
                self.dwrite
                    .CreateTextLayout(utf16, &fmt, max_w.max(1.0), max_h.max(1.0))?;
            if tabular_figures {
                let _ = layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: utf16.len() as u32,
                    },
                );
            }
            if let Ok(l2) = layout.cast::<IDWriteTextLayout2>() {
                let _ = l2.SetOpticalAlignment(DWRITE_OPTICAL_ALIGNMENT_NO_SIDE_BEARINGS);
            }
            Ok(layout)
        }
    }

    /// Build a DirectWrite layout strictly clamped to `max_lines`, inserting a clean
    /// ellipsis (`…`) on the final line whenever multi-line content overflows.
    #[allow(clippy::too_many_arguments)]
    fn build_clamped_layout(
        &self,
        text: &str,
        size: f32,
        line_h: f32,
        weight: u16,
        align: Align,
        max_lines: u8,
        v_center: bool,
        max_w: f32,
        max_h: f32,
        tabular_figures: bool,
    ) -> Result<IDWriteTextLayout> {
        let size = size.max(6.0);
        let line_h = if line_h > 0.0 {
            line_h
        } else {
            default_line_h(size)
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();

        if max_lines <= 1 {
            return self.build_raw_layout(
                &utf16,
                size,
                line_h,
                weight,
                align,
                false,
                v_center,
                max_w,
                max_h,
                tabular_figures,
            );
        }

        // Measure unconstrained height first so DirectWrite reveals exact wrapped line count.
        let full = self.build_raw_layout(
            &utf16,
            size,
            line_h,
            weight,
            align,
            true,
            v_center,
            max_w,
            1e5,
            tabular_figures,
        )?;
        let mut line_buf = [DWRITE_LINE_METRICS::default(); 8];
        let mut actual_lines = 0u32;
        let _ = unsafe { full.GetLineMetrics(Some(&mut line_buf), &mut actual_lines) };

        if actual_lines <= max_lines as u32 {
            unsafe {
                let _ = full.SetMaxHeight(max_h.max(1.0));
            }
            return Ok(full);
        }

        // Compute safe upper bound from the first `max_lines` wrapped lines.
        let visible_cap = (max_lines as usize).min(line_buf.len());
        let hi_sum: usize = line_buf[..visible_cap]
            .iter()
            .map(|m| m.length as usize)
            .sum();
        let mut hi = if hi_sum > 0 {
            hi_sum.min(utf16.len())
        } else {
            utf16.len()
        };
        let mut lo = 0usize;
        let mut best_len = 0usize;
        let mut candidate: Vec<u16> = Vec::with_capacity(hi + 1);

        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let cut = snap_utf16_boundary(&utf16, mid);
            if cut == 0 {
                break;
            }
            candidate.clear();
            candidate.extend_from_slice(trim_trailing_ws_utf16(&utf16[..cut]));
            candidate.push(0x2026); // '…'

            let fits = self
                .build_raw_layout(
                    &candidate,
                    size,
                    line_h,
                    weight,
                    align,
                    true,
                    false,
                    max_w,
                    1e5,
                    tabular_figures,
                )
                .map(|l| layout_line_count(&l) <= max_lines as u32)
                .unwrap_or(false);

            if fits {
                best_len = cut;
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }

        candidate.clear();
        candidate.extend_from_slice(trim_trailing_ws_utf16(&utf16[..best_len]));
        candidate.push(0x2026);

        self.build_raw_layout(
            &candidate,
            size,
            line_h,
            weight,
            align,
            true,
            v_center,
            max_w,
            max_h,
            tabular_figures,
        )
    }

    fn ensure_scratch_bitmap(&self, w: u32, h: u32, scale: f32) -> Result<ID2D1Bitmap1> {
        let scale_bits = scale.to_bits();
        if let Some(ref existing) = *self.scratch_bmp.borrow() {
            if existing.w == w && existing.h == h && existing.scale_bits == scale_bits {
                return Ok(existing.bmp.clone());
            }
        }
        let dpi = 96.0 * scale;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let bmp = unsafe {
            self.scratch_dc.borrow().CreateBitmap(
                D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                None,
                0,
                &props,
            )?
        };
        *self.scratch_bmp.borrow_mut() = Some(ScratchBitmap {
            w,
            h,
            scale_bits,
            bmp: bmp.clone(),
        });
        Ok(bmp)
    }
}

/// Reusable DirectComposition visual painted by [`TextEngine`] at native physical DPI.
pub struct TextSurface {
    pub visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    engine: Rc<TextEngine>,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    size_px: Cell<(i32, i32)>,
    pad_dip: Cell<f32>,
    painted: Cell<u64>,
}

impl TextSurface {
    /// Returns `true` if the underlying graphics device was reset since the last paint.
    pub fn stale(&self) -> bool {
        self.painted.get() != self.engine.generation()
    }

    /// Shadow bleed padding (in DIPs) currently baked around all four edges of the surface.
    #[allow(dead_code)]
    pub fn pad_dip(&self) -> f32 {
        self.pad_dip.get()
    }

    /// Position this text surface so its logical text box starts at `(x_dip, y_dip)` in
    /// parent coordinates, automatically compensating for [`SHADOW_PAD_DIP`] and snapping
    /// to exact physical pixels.
    pub fn place(&self, x_dip: f32, y_dip: f32, scale: f32) {
        let pad = self.pad_dip.get();
        let x_px = ((x_dip - pad) * scale).round();
        let y_px = ((y_dip - pad) * scale).round();
        let _ = self.visual.SetOffset(Vector3 {
            X: x_px,
            Y: y_px,
            Z: 0.0,
        });
    }

    /// Position this text surface directly at physical pixel coordinates `(x_px, y_px)`.
    #[allow(dead_code)]
    pub fn place_exact_px(&self, x_px: f32, y_px: f32) {
        let _ = self.visual.SetOffset(Vector3 {
            X: x_px.round(),
            Y: y_px.round(),
            Z: 0.0,
        });
    }

    #[allow(dead_code)]
    pub fn set_visible(&self, visible: bool) {
        let _ = self.visual.SetIsVisible(visible);
    }

    /// Hide the surface without touching/allocating a drawing surface.
    pub fn clear(&self) {
        let _ = self.visual.SetIsVisible(false);
    }

    /// Paint a single- or multi-line shadowed icon label into logical DIP size `(w_dip, h_dip)`.
    pub fn paint_label(
        &self,
        w_dip: f32,
        h_dip: f32,
        scale: f32,
        spec: &LabelSpec<'_>,
    ) -> Result<()> {
        if spec.text.is_empty() || w_dip <= 0.5 || h_dip <= 0.5 || scale <= 0.0 {
            self.clear();
            return Ok(());
        }
        let scale = scale.clamp(0.5, 6.0);
        let pad_px = (SHADOW_PAD_DIP * scale).round();
        let pad_dip = pad_px / scale;
        let inner_w_px = (w_dip * scale).round().max(1.0);
        let inner_h_px = (h_dip * scale).round().max(1.0);
        let inner_w_dip = inner_w_px / scale;
        let inner_h_dip = inner_h_px / scale;
        let total_w_px = (inner_w_px + pad_px * 2.0) as i32;
        let total_h_px = (inner_h_px + pad_px * 2.0) as i32;

        let line_h = if spec.line_h > 0.0 {
            spec.line_h
        } else {
            default_line_h(spec.font_size)
        };
        let layout = self.engine.build_clamped_layout(
            spec.text,
            spec.font_size,
            line_h,
            spec.weight,
            spec.align,
            spec.max_lines.max(1),
            spec.v_center,
            inner_w_dip,
            inner_h_dip,
            true,
        )?;

        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut metrics);
        }

        // Step 1: Render crisp alpha mask onto scratch bitmap on the same ID2D1Device.
        let scratch =
            self.engine
                .ensure_scratch_bitmap(total_w_px as u32, total_h_px as u32, scale)?;
        unsafe {
            let sdc = self.engine.scratch_dc.borrow();
            sdc.SetTarget(&scratch);
            sdc.SetDpi(96.0 * scale, 96.0 * scale);
            sdc.SetTransform(&IDENTITY_MATRIX);
            sdc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            sdc.SetTextRenderingParams(&self.engine.rendering_params);
            sdc.BeginDraw();
            let draw_res = (|| -> Result<()> {
                sdc.Clear(None);
                let mask_brush = sdc.CreateSolidColorBrush(&d2d_color(Color::WHITE), None)?;
                sdc.DrawTextLayout(
                    Vector2 {
                        X: pad_dip,
                        Y: pad_dip,
                    },
                    &layout,
                    &mask_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                Ok(())
            })();
            let end_res = sdc.EndDraw(None, None);
            // Always unbind target before reading `scratch` on the composition DC.
            sdc.SetTarget(None);
            draw_res?;
            end_res?;
        }

        // Step 2: Paint optional pill + GPU Gaussian halo + razor-sharp foreground text.
        let fg = spec.color.unwrap_or_else(|| spec.tone.default_text_color());
        let pill_style = tone_pill_style(spec.tone, spec.pill_boost);
        let shadows = tone_shadows(spec.tone);

        let interop = self.prepare_surface(total_w_px, total_h_px)?;
        unsafe {
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            let draw_res = (|| -> Result<()> {
                configure_surface_dc(&dc, &self.engine.rendering_params, scale, at);
                dc.Clear(None);

                if let Some(pill) = pill_style {
                    if metrics.width > 0.5 && metrics.height > 0.5 {
                        draw_fitted_pill(
                            &dc,
                            pad_dip + metrics.left,
                            pad_dip + metrics.top,
                            metrics.width,
                            metrics.height,
                            pad_dip,
                            inner_w_dip,
                            inner_h_dip,
                            scale,
                            pill,
                        )?;
                    }
                }

                draw_shadow_passes(&dc, &scratch, shadows)?;

                let fg_brush = dc.CreateSolidColorBrush(&d2d_color(fg), None)?;
                dc.DrawTextLayout(
                    Vector2 {
                        X: pad_dip,
                        Y: pad_dip,
                    },
                    &layout,
                    &fg_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                Ok(())
            })();
            let end_res = interop.EndDraw();
            draw_res?;
            end_res?;
        }

        self.pad_dip.set(pad_dip);
        self.painted.set(self.engine.generation());
        let _ = self.visual.SetIsVisible(true);
        Ok(())
    }

    /// Paint a search-result two-part label (primary 1-line app name + optional muted folder tag).
    pub fn paint_two_part_label(
        &self,
        w_dip: f32,
        h_dip: f32,
        scale: f32,
        spec: &TwoPartLabelSpec<'_>,
    ) -> Result<()> {
        if spec.primary.is_empty() || w_dip <= 0.5 || h_dip <= 0.5 || scale <= 0.0 {
            self.clear();
            return Ok(());
        }
        let scale = scale.clamp(0.5, 6.0);
        let pad_px = (SHADOW_PAD_DIP * scale).round();
        let pad_dip = pad_px / scale;
        let inner_w_px = (w_dip * scale).round().max(1.0);
        let inner_h_px = (h_dip * scale).round().max(1.0);
        let inner_w_dip = inner_w_px / scale;
        let inner_h_dip = inner_h_px / scale;
        let total_w_px = (inner_w_px + pad_px * 2.0) as i32;
        let total_h_px = (inner_h_px + pad_px * 2.0) as i32;

        let p_lh = if spec.primary_line_h > 0.0 {
            spec.primary_line_h
        } else {
            default_line_h(spec.primary_size)
        };
        let primary_layout = self.engine.build_clamped_layout(
            spec.primary,
            spec.primary_size,
            p_lh,
            spec.weight,
            Align::Center,
            1,
            false,
            inner_w_dip,
            p_lh.min(inner_h_dip),
            true,
        )?;
        let mut pm = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = primary_layout.GetMetrics(&mut pm);
        }

        let sec_y_dip = snap_dip(p_lh + 1.0, scale);
        let s_lh = if spec.secondary_line_h > 0.0 {
            spec.secondary_line_h
        } else {
            default_line_h(spec.secondary_size)
        };
        let secondary_layout = spec
            .secondary
            .filter(|s| !s.is_empty() && sec_y_dip + 4.0 < inner_h_dip)
            .and_then(|s| {
                self.engine
                    .build_clamped_layout(
                        s,
                        spec.secondary_size,
                        s_lh,
                        500,
                        Align::Center,
                        1,
                        false,
                        inner_w_dip,
                        (inner_h_dip - sec_y_dip).max(1.0),
                        true,
                    )
                    .ok()
            });

        let mut bounds_left = pm.left;
        let bounds_top = pm.top;
        let mut bounds_right = pm.left + pm.width;
        let mut bounds_bottom = pm.top + pm.height;
        if let Some(ref sl) = secondary_layout {
            let mut sm = DWRITE_TEXT_METRICS::default();
            if unsafe { sl.GetMetrics(&mut sm) }.is_ok() && sm.width > 0.5 {
                bounds_left = bounds_left.min(sm.left);
                bounds_right = bounds_right.max(sm.left + sm.width);
                bounds_bottom = bounds_bottom.max(sec_y_dip + sm.top + sm.height);
            }
        }

        let scratch =
            self.engine
                .ensure_scratch_bitmap(total_w_px as u32, total_h_px as u32, scale)?;
        unsafe {
            let sdc = self.engine.scratch_dc.borrow();
            sdc.SetTarget(&scratch);
            sdc.SetDpi(96.0 * scale, 96.0 * scale);
            sdc.SetTransform(&IDENTITY_MATRIX);
            sdc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            sdc.SetTextRenderingParams(&self.engine.rendering_params);
            sdc.BeginDraw();
            let draw_res = (|| -> Result<()> {
                sdc.Clear(None);
                let p_mask = sdc.CreateSolidColorBrush(&d2d_color(Color::WHITE), None)?;
                sdc.DrawTextLayout(
                    Vector2 {
                        X: pad_dip,
                        Y: pad_dip,
                    },
                    &primary_layout,
                    &p_mask,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                if let Some(ref sl) = secondary_layout {
                    let s_mask =
                        sdc.CreateSolidColorBrush(&d2d_color(Color::WHITE.alpha(0.75)), None)?;
                    sdc.DrawTextLayout(
                        Vector2 {
                            X: pad_dip,
                            Y: pad_dip + sec_y_dip,
                        },
                        sl,
                        &s_mask,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                Ok(())
            })();
            let end_res = sdc.EndDraw(None, None);
            sdc.SetTarget(None);
            draw_res?;
            end_res?;
        }

        let fg_primary = spec
            .primary_color
            .unwrap_or_else(|| spec.tone.default_text_color());
        let fg_secondary = spec
            .secondary_color
            .unwrap_or_else(|| spec.tone.secondary_text_color());
        let pill_style = tone_pill_style(spec.tone, spec.pill_boost);
        let shadows = tone_shadows(spec.tone);

        let interop = self.prepare_surface(total_w_px, total_h_px)?;
        unsafe {
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            let draw_res = (|| -> Result<()> {
                configure_surface_dc(&dc, &self.engine.rendering_params, scale, at);
                dc.Clear(None);

                if let Some(pill) = pill_style {
                    let bw = bounds_right - bounds_left;
                    let bh = bounds_bottom - bounds_top;
                    if bw > 0.5 && bh > 0.5 {
                        draw_fitted_pill(
                            &dc,
                            pad_dip + bounds_left,
                            pad_dip + bounds_top,
                            bw,
                            bh,
                            pad_dip,
                            inner_w_dip,
                            inner_h_dip,
                            scale,
                            pill,
                        )?;
                    }
                }

                draw_shadow_passes(&dc, &scratch, shadows)?;

                let p_brush = dc.CreateSolidColorBrush(&d2d_color(fg_primary), None)?;
                dc.DrawTextLayout(
                    Vector2 {
                        X: pad_dip,
                        Y: pad_dip,
                    },
                    &primary_layout,
                    &p_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                if let Some(ref sl) = secondary_layout {
                    let s_brush = dc.CreateSolidColorBrush(&d2d_color(fg_secondary), None)?;
                    dc.DrawTextLayout(
                        Vector2 {
                            X: pad_dip,
                            Y: pad_dip + sec_y_dip,
                        },
                        sl,
                        &s_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                Ok(())
            })();
            let end_res = interop.EndDraw();
            draw_res?;
            end_res?;
        }

        self.pad_dip.set(pad_dip);
        self.painted.set(self.engine.generation());
        let _ = self.visual.SetIsVisible(true);
        Ok(())
    }

    /// Paint crisp unshadowed UI text (taskbar clock/date, tooltips, chrome text) with zero padding.
    #[allow(dead_code)]
    pub fn paint_plain(
        &self,
        w_dip: f32,
        h_dip: f32,
        scale: f32,
        spec: &PlainTextSpec<'_>,
    ) -> Result<()> {
        if spec.text.is_empty() || w_dip <= 0.5 || h_dip <= 0.5 || scale <= 0.0 {
            self.clear();
            return Ok(());
        }
        let scale = scale.clamp(0.5, 6.0);
        let px_w = (w_dip * scale).round().max(1.0) as i32;
        let px_h = (h_dip * scale).round().max(1.0) as i32;
        let dip_w = px_w as f32 / scale;
        let dip_h = px_h as f32 / scale;

        let line_h = if spec.line_h > 0.0 {
            spec.line_h
        } else {
            default_line_h(spec.font_size)
        };
        let layout = self.engine.build_clamped_layout(
            spec.text,
            spec.font_size,
            line_h,
            spec.weight,
            spec.align,
            spec.max_lines.max(1),
            spec.v_center,
            dip_w,
            dip_h,
            spec.tabular_figures,
        )?;

        let interop = self.prepare_surface(px_w, px_h)?;
        unsafe {
            let mut at = POINT::default();
            let dc: ID2D1DeviceContext = interop.BeginDraw(None, &mut at)?;
            let draw_res = (|| -> Result<()> {
                configure_surface_dc(&dc, &self.engine.rendering_params, scale, at);
                dc.Clear(None);
                let brush = dc.CreateSolidColorBrush(&d2d_color(spec.color), None)?;
                dc.DrawTextLayout(
                    Vector2 { X: 0.0, Y: 0.0 },
                    &layout,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                Ok(())
            })();
            let end_res = interop.EndDraw();
            draw_res?;
            end_res?;
        }

        self.pad_dip.set(0.0);
        self.painted.set(self.engine.generation());
        let _ = self.visual.SetIsVisible(true);
        Ok(())
    }

    fn prepare_surface(&self, px_w: i32, px_h: i32) -> Result<ICompositionDrawingSurfaceInterop> {
        let px = (px_w.max(1), px_h.max(1));
        unsafe {
            let mut slot = self.surface.borrow_mut();
            if slot.is_none() {
                let s = self.engine.surfaces.CreateDrawingSurface(
                    Size {
                        Width: px.0 as f32,
                        Height: px.1 as f32,
                    },
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    DirectXAlphaMode::Premultiplied,
                )?;
                self.brush.SetSurface(&s)?;
                self.brush.SetStretch(CompositionStretch::None)?;
                self.brush.SetHorizontalAlignmentRatio(0.0)?;
                self.brush.SetVerticalAlignmentRatio(0.0)?;
                self.visual.SetBrush(&self.brush)?;
                *slot = Some(s);
                self.size_px.set(px);
            }
            let interop: ICompositionDrawingSurfaceInterop = slot.as_ref().unwrap().cast()?;
            if self.size_px.get() != px {
                interop.Resize(SIZE { cx: px.0, cy: px.1 })?;
                self.size_px.set(px);
            }
            self.visual.SetSize(Vector2 {
                X: px.0 as f32,
                Y: px.1 as f32,
            })?;
            Ok(interop)
        }
    }
}

unsafe fn configure_surface_dc(
    dc: &ID2D1DeviceContext,
    params: &IDWriteRenderingParams,
    scale: f32,
    at: POINT,
) {
    dc.SetDpi(96.0 * scale, 96.0 * scale);
    let tx = Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: at.x as f32 / scale,
        M32: at.y as f32 / scale,
    };
    dc.SetTransform(&tx);
    dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
    dc.SetTextRenderingParams(params);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_fitted_pill(
    dc: &ID2D1DeviceContext,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    pad_dip: f32,
    inner_w_dip: f32,
    inner_h_dip: f32,
    scale: f32,
    pill: PillStyle,
) -> Result<()> {
    let pad_x = 5.5;
    let pad_y = 2.0;
    let min_x = (1.0 / scale).min(pad_dip);
    let max_r = pad_dip + inner_w_dip + (pad_dip - min_x).max(0.0);
    let max_b = pad_dip + inner_h_dip + (pad_dip - min_x).max(0.0);

    let x0 = snap_dip((left - pad_x).max(min_x), scale);
    let y0 = snap_dip((top - pad_y).max(min_x), scale);
    let x1 = snap_dip((left + width + pad_x).min(max_r), scale);
    let y1 = snap_dip((top + height + pad_y).min(max_b), scale);
    if x1 - x0 <= 1.0 || y1 - y0 <= 1.0 {
        return Ok(());
    }
    let radius = 5.5f32.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5);
    let rr = D2D1_ROUNDED_RECT {
        rect: d2d_rect(x0, y0, x1 - x0, y1 - y0),
        radiusX: radius,
        radiusY: radius,
    };
    let fill_brush = dc.CreateSolidColorBrush(&d2d_color(pill.fill), None)?;
    dc.FillRoundedRectangle(&rr, &fill_brush);

    if let Some(stroke_col) = pill.stroke {
        let stroke_w = (0.75 * scale).round().max(1.0) / scale;
        let half = stroke_w * 0.5;
        let srr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: x0 + half,
                top: y0 + half,
                right: x1 - half,
                bottom: y1 - half,
            },
            radiusX: (radius - half).max(0.0),
            radiusY: (radius - half).max(0.0),
        };
        let stroke_brush = dc.CreateSolidColorBrush(&d2d_color(stroke_col), None)?;
        dc.DrawRoundedRectangle(&srr, &stroke_brush, stroke_w, None);
    }
    Ok(())
}

unsafe fn draw_shadow_passes(
    dc: &ID2D1DeviceContext,
    glyph_mask: &ID2D1Bitmap1,
    passes: &[ShadowPass],
) -> Result<()> {
    if passes.is_empty() {
        return Ok(());
    }
    let shadow = dc.CreateEffect(&CLSID_D2D1Shadow)?;
    let mask_img: ID2D1Image = glyph_mask.cast()?;
    shadow.SetInput(0, &mask_img, true);
    let opt_bytes = (D2D1_SHADOW_OPTIMIZATION_BALANCED.0 as u32).to_ne_bytes();
    shadow.SetValue(
        D2D1_SHADOW_PROP_OPTIMIZATION.0 as u32,
        D2D1_PROPERTY_TYPE_ENUM,
        &opt_bytes,
    )?;

    for pass in passes {
        shadow.SetValue(
            D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32,
            D2D1_PROPERTY_TYPE_FLOAT,
            &pass.std_dev.to_ne_bytes(),
        )?;
        let rgba = vec4_bytes(pass.color);
        shadow.SetValue(
            D2D1_SHADOW_PROP_COLOR.0 as u32,
            D2D1_PROPERTY_TYPE_VECTOR4,
            &rgba,
        )?;
        let out = shadow.GetOutput()?;
        let offset = Vector2 {
            X: pass.offset_x,
            Y: pass.offset_y,
        };
        dc.DrawImage(
            &out,
            Some(&offset),
            None,
            D2D1_INTERPOLATION_MODE_LINEAR,
            D2D1_COMPOSITE_MODE_SOURCE_OVER,
        );
    }
    Ok(())
}

fn tone_pill_style(tone: LabelTone, pill_boost: bool) -> Option<PillStyle> {
    match tone {
        LabelTone::WallpaperLight => pill_boost.then(|| PillStyle {
            fill: Color::from_hsl(224.0, 0.24, 0.08).alpha(0.42),
            stroke: Some(Color::WHITE.alpha(0.14)),
        }),
        LabelTone::WallpaperDarkOnLight => Some(PillStyle {
            fill: Color::WHITE.alpha(if pill_boost { 0.68 } else { 0.48 }),
            stroke: Some(Color::WHITE.alpha(if pill_boost { 0.84 } else { 0.56 })),
        }),
        LabelTone::CardDark => pill_boost.then(|| PillStyle {
            fill: Color::WHITE.alpha(0.10),
            stroke: None,
        }),
        LabelTone::CardLight => pill_boost.then(|| PillStyle {
            fill: Color::BLACK.alpha(0.06),
            stroke: None,
        }),
    }
}

const WALLPAPER_LIGHT_SHADOWS: &[ShadowPass] = &[
    ShadowPass {
        std_dev: 2.2,
        color: Color::BLACK.alpha(0.72),
        offset_x: 0.0,
        offset_y: 1.0,
    },
    ShadowPass {
        std_dev: 0.85,
        color: Color::BLACK.alpha(0.68),
        offset_x: 0.0,
        offset_y: 0.35,
    },
];

const WALLPAPER_DARK_ON_LIGHT_SHADOWS: &[ShadowPass] = &[ShadowPass {
    std_dev: 1.6,
    color: Color::WHITE.alpha(0.78),
    offset_x: 0.0,
    offset_y: 0.5,
}];

const CARD_DARK_SHADOWS: &[ShadowPass] = &[ShadowPass {
    std_dev: 1.4,
    color: Color::BLACK.alpha(0.55),
    offset_x: 0.0,
    offset_y: 0.7,
}];

const CARD_LIGHT_SHADOWS: &[ShadowPass] = &[ShadowPass {
    std_dev: 1.2,
    color: Color::WHITE.alpha(0.62),
    offset_x: 0.0,
    offset_y: 0.5,
}];

fn tone_shadows(tone: LabelTone) -> &'static [ShadowPass] {
    match tone {
        LabelTone::WallpaperLight => WALLPAPER_LIGHT_SHADOWS,
        LabelTone::WallpaperDarkOnLight => WALLPAPER_DARK_ON_LIGHT_SHADOWS,
        LabelTone::CardDark => CARD_DARK_SHADOWS,
        LabelTone::CardLight => CARD_LIGHT_SHADOWS,
    }
}

fn layout_line_count(layout: &IDWriteTextLayout) -> u32 {
    let mut buf = [DWRITE_LINE_METRICS::default(); 8];
    let mut actual = 0u32;
    let _ = unsafe { layout.GetLineMetrics(Some(&mut buf), &mut actual) };
    actual
}

fn default_line_h(size: f32) -> f32 {
    (size * 1.24).ceil().max(size + 2.0)
}

fn baseline_for_line_h(size: f32, line_h: f32) -> f32 {
    let min_b = (size * 0.75).min((line_h - 1.0).max(1.0));
    let max_b = (line_h - (size * 0.22).max(2.0)).max(min_b);
    (line_h * 0.76).clamp(min_b, max_b)
}

fn snap_utf16_boundary(utf16: &[u16], mut idx: usize) -> usize {
    idx = idx.min(utf16.len());
    while idx > 0 && idx < utf16.len() && (0xDC00..=0xDFFF).contains(&utf16[idx]) {
        idx -= 1;
    }
    idx
}

fn trim_trailing_ws_utf16(mut slice: &[u16]) -> &[u16] {
    while let Some(&last) = slice.last() {
        if matches!(last, 0x0020 | 0x0009 | 0x000A | 0x000D | 0x3000) {
            slice = &slice[..slice.len() - 1];
        } else {
            break;
        }
    }
    slice
}

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn d2d_rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn vec4_bytes(c: Color) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&c.r.to_ne_bytes());
    out[4..8].copy_from_slice(&c.g.to_ne_bytes());
    out[8..12].copy_from_slice(&c.b.to_ne_bytes());
    out[12..16].copy_from_slice(&c.a.to_ne_bytes());
    out
}
