use serde::{Deserialize, Serialize};
use smooth_motion::{Speed, Style};

pub const BOARD_VERSION: u32 = 1;
pub const MAX_DOCK_ITEMS: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Board {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub pages: Vec<Page>,
    #[serde(default)]
    pub dock: Vec<AppItem>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub background: BackgroundConfig,
    #[serde(default)]
    pub custom_backgrounds: Vec<CustomBackground>,
}

fn default_version() -> u32 {
    BOARD_VERSION
}

impl Default for Board {
    fn default() -> Self {
        Self {
            version: BOARD_VERSION,
            pages: vec![Page::new("page-1")],
            dock: Vec::new(),
            settings: Settings::default(),
            background: BackgroundConfig::default(),
            custom_backgrounds: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub id: String,
    #[serde(default)]
    pub slots: Vec<Slot>,
}

impl Page {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), slots: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Slot {
    App(AppItem),
    Folder(FolderItem),
}

impl Slot {
    pub fn id(&self) -> &str {
        match self {
            Slot::App(a) => &a.id,
            Slot::Folder(f) => &f.id,
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Slot::App(a) => &a.name,
            Slot::Folder(f) => &f.name,
        }
    }
    pub fn is_folder(&self) -> bool {
        matches!(self, Slot::Folder(_))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppItem {
    pub id: String,
    pub name: String,
    pub target: AppTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_hex: Option<String>,
}

impl AppItem {
    pub fn dedup_key(&self) -> String {
        self.target.dedup_key()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppTarget {
    ShellApp { aumid: String },
    Executable {
        path: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        workdir: String,
    },
    Url { url: String },
    FolderPath { path: String },
}

impl AppTarget {
    pub fn dedup_key(&self) -> String {
        match self {
            AppTarget::ShellApp { aumid } => format!("aumid:{}", aumid.to_lowercase()),
            AppTarget::Executable { path, args, .. } => {
                if args.is_empty() {
                    format!("exe:{}", path.to_lowercase())
                } else {
                    format!("exe:{}|{}", path.to_lowercase(), args.to_lowercase())
                }
            }
            AppTarget::Url { url } => format!("url:{}", url.trim().to_lowercase()),
            AppTarget::FolderPath { path } => format!("dir:{}", path.to_lowercase()),
        }
    }

    pub fn display_summary(&self) -> String {
        match self {
            AppTarget::ShellApp { aumid } => format!("shell:AppsFolder\\{aumid}"),
            AppTarget::Executable { path, args, .. } => {
                if args.is_empty() {
                    path.clone()
                } else {
                    format!("{path} {args}")
                }
            }
            AppTarget::Url { url } => url.clone(),
            AppTarget::FolderPath { path } => path.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub items: Vec<AppItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    /// Win32 MOD_* flags: MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4, MOD_WIN=8
    pub modifiers: u32,
    /// Win32 virtual key code (e.g. VK_SPACE = 0x20)
    pub vk: u32,
}

pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;
pub const VK_SPACE: u32 = 0x20;

impl Default for HotkeySpec {
    fn default() -> Self {
        Self { modifiers: MOD_ALT, vk: VK_SPACE }
    }
}

impl HotkeySpec {
    pub fn presets() -> &'static [HotkeySpec] {
        &[
            HotkeySpec { modifiers: MOD_ALT, vk: VK_SPACE },
            HotkeySpec { modifiers: MOD_CONTROL, vk: VK_SPACE },
            HotkeySpec { modifiers: MOD_WIN | MOD_SHIFT, vk: VK_SPACE },
            HotkeySpec { modifiers: MOD_CONTROL | MOD_ALT, vk: VK_SPACE },
            HotkeySpec { modifiers: MOD_ALT, vk: 0x51 }, // Alt+Q
            HotkeySpec { modifiers: 0, vk: 0x77 },       // F8
            HotkeySpec { modifiers: 0, vk: 0x78 },       // F9
            HotkeySpec { modifiers: 0, vk: 0x79 },       // F10
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionStylePref {
    #[default]
    Springy,
    Calm,
}

impl From<MotionStylePref> for Style {
    fn from(value: MotionStylePref) -> Self {
        match value {
            MotionStylePref::Springy => Style::Springy,
            MotionStylePref::Calm => Style::Calm,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionSpeedPref {
    Relaxed,
    #[default]
    Normal,
    Snappy,
}

impl From<MotionSpeedPref> for Speed {
    fn from(value: MotionSpeedPref) -> Self {
        match value {
            MotionSpeedPref::Relaxed => Speed::Relaxed,
            MotionSpeedPref::Normal => Speed::Normal,
            MotionSpeedPref::Snappy => Speed::Snappy,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub hotkey: HotkeySpec,
    #[serde(default = "default_cols")]
    pub cols: usize,
    #[serde(default = "default_rows")]
    pub rows: usize,
    #[serde(default = "default_icon_size")]
    pub icon_size: f32,
    #[serde(default)]
    pub motion_style: MotionStylePref,
    #[serde(default)]
    pub motion_speed: MotionSpeedPref,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub launch_at_startup: bool,
    #[serde(default = "default_true")]
    pub close_on_launch: bool,
}

fn default_cols() -> usize {
    6
}
fn default_rows() -> usize {
    4
}
fn default_icon_size() -> f32 {
    68.0
}
fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: HotkeySpec::default(),
            cols: default_cols(),
            rows: default_rows(),
            icon_size: default_icon_size(),
            motion_style: MotionStylePref::default(),
            motion_speed: MotionSpeedPref::default(),
            theme: ThemeMode::default(),
            launch_at_startup: false,
            close_on_launch: true,
        }
    }
}

impl Settings {
    pub fn capacity(&self) -> usize {
        self.cols.clamp(4, 10) * self.rows.clamp(3, 7)
    }

    pub fn motion(&self, reduced: bool) -> smooth_motion::Motion {
        smooth_motion::Motion {
            style: self.motion_style.into(),
            speed: self.motion_speed.into(),
            reduced,
        }
    }

    pub fn sanitize(&mut self) {
        self.cols = self.cols.clamp(4, 10);
        self.rows = self.rows.clamp(3, 7);
        self.icon_size = self.icon_size.clamp(48.0, 96.0);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackgroundConfig {
    #[serde(default)]
    pub active: BackgroundKind,
    #[serde(default = "default_dim")]
    pub dim_opacity: f32,
    #[serde(default = "default_true")]
    pub parallax: bool,
}

fn default_dim() -> f32 {
    0.22
}

impl Default for BackgroundConfig {
    fn default() -> Self {
        Self {
            active: BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk),
            dim_opacity: default_dim(),
            parallax: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackgroundKind {
    LiveDesktopBlur,
    BuiltinShader(BuiltinPreset),
    CustomImage { id: String, path: String },
    CustomVideo { id: String, path: String, #[serde(default = "default_true")] muted: bool },
    CustomShader { id: String, path: String },
    CustomModel3D { id: String, path: String },
}

impl Default for BackgroundKind {
    fn default() -> Self {
        BackgroundKind::BuiltinShader(BuiltinPreset::AuroraSilk)
    }
}

impl BackgroundKind {
    pub fn label(&self) -> &'static str {
        match self {
            BackgroundKind::LiveDesktopBlur => "Live Desktop Blur",
            BackgroundKind::BuiltinShader(p) => p.label(),
            BackgroundKind::CustomImage { .. } => "Custom Image",
            BackgroundKind::CustomVideo { .. } => "Custom Video",
            BackgroundKind::CustomShader { .. } => "Custom Shader",
            BackgroundKind::CustomModel3D { .. } => "Custom 3D Model",
        }
    }

    pub fn needs_animation_tick(&self) -> bool {
        matches!(
            self,
            BackgroundKind::BuiltinShader(_)
                | BackgroundKind::CustomShader { .. }
                | BackgroundKind::CustomModel3D { .. }
        )
    }

    pub fn custom_id(&self) -> Option<&str> {
        match self {
            BackgroundKind::CustomImage { id, .. }
            | BackgroundKind::CustomVideo { id, .. }
            | BackgroundKind::CustomShader { id, .. }
            | BackgroundKind::CustomModel3D { id, .. } => Some(id.as_str()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinPreset {
    AuroraSilk,
    LiquidNebula,
    CyberGrid3D,
    CrystalWarp3D,
}

impl BuiltinPreset {
    pub const ALL: [BuiltinPreset; 4] = [
        BuiltinPreset::AuroraSilk,
        BuiltinPreset::LiquidNebula,
        BuiltinPreset::CyberGrid3D,
        BuiltinPreset::CrystalWarp3D,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BuiltinPreset::AuroraSilk => "Aurora Silk",
            BuiltinPreset::LiquidNebula => "Liquid Nebula",
            BuiltinPreset::CyberGrid3D => "Cyber Grid 3D",
            BuiltinPreset::CrystalWarp3D => "Crystal Warp 3D",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            BuiltinPreset::AuroraSilk => "Flowing northern lights",
            BuiltinPreset::LiquidNebula => "Iridescent silk plasma",
            BuiltinPreset::CyberGrid3D => "Synthwave horizon grid",
            BuiltinPreset::CrystalWarp3D => "Raymarched glass prism",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomBgType {
    Image,
    Video,
    Shader,
    Model3D,
}

impl CustomBgType {
    pub fn label(self) -> &'static str {
        match self {
            CustomBgType::Image => "Image",
            CustomBgType::Video => "Video",
            CustomBgType::Shader => "HLSL Shader",
            CustomBgType::Model3D => "3D OBJ",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif" => Some(Self::Image),
            "mp4" | "webm" | "mov" | "m4v" | "wmv" | "mkv" => Some(Self::Video),
            "hlsl" | "ps" | "glsl" => Some(Self::Shader),
            "obj" => Some(Self::Model3D),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomBackground {
    pub id: String,
    pub name: String,
    pub kind: CustomBgType,
    pub path: String,
}

impl CustomBackground {
    pub fn to_background_kind(&self) -> BackgroundKind {
        match self.kind {
            CustomBgType::Image => BackgroundKind::CustomImage {
                id: self.id.clone(),
                path: self.path.clone(),
            },
            CustomBgType::Video => BackgroundKind::CustomVideo {
                id: self.id.clone(),
                path: self.path.clone(),
                muted: true,
            },
            CustomBgType::Shader => BackgroundKind::CustomShader {
                id: self.id.clone(),
                path: self.path.clone(),
            },
            CustomBgType::Model3D => BackgroundKind::CustomModel3D {
                id: self.id.clone(),
                path: self.path.clone(),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemLocation {
    PageSlot { page: usize, slot: usize },
    FolderItem { page: usize, folder: usize, item: usize },
    Dock { index: usize },
}

pub fn make_id(prefix: &str, seed: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{prefix}-{hash:016x}")
}
