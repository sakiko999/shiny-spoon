//! Pure-Rust Glass Taskbar state merging, deduplication, layout, hit-testing, and context menus.
//! Zero Windows dependencies so all logic is deterministically unit-testable on any host.

use crate::layout::{ItemPage, Typography, MIN_VIEW_HEIGHT, MIN_VIEW_WIDTH};
use crate::model::{AppItem, AppTarget, MAX_DOCK_ITEMS};
use smooth_shapes::{rect, Rect};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub const TASKBAR_BOTTOM_MARGIN: f32 = 10.0;
pub const TASKBAR_OUTER_MARGIN: f32 = 12.0;
pub const TASKBAR_TOP_CLEARANCE: f32 = 6.0;
pub const TASKBAR_ISLAND_GAP: f32 = 10.0;
pub const TASKBAR_BASE_HEIGHT: f32 = 48.0;
pub const TASKBAR_SLOT_WIDTH: f32 = 44.0;
pub const TASKBAR_HOME_WIDTH: f32 = 42.0;
pub const TASKBAR_OVERFLOW_WIDTH: f32 = 40.0;
pub const TASKBAR_DIVIDER_SLOT: f32 = 13.0;
pub const TASKBAR_QUICK_BTN_W: f32 = 34.0;
pub const TASKBAR_QUICK_GAP: f32 = 2.0;
pub const TASKBAR_SHOW_DESKTOP_W: f32 = 30.0;
pub const TASKBAR_PAD_X: f32 = 10.0;
pub const TASKBAR_RIGHT_PAD_X: f32 = 8.0;
pub const MAX_TASKBAR_PINS: usize = MAX_DOCK_ITEMS;

/// Snapshot of a single trackable top-level Win32 application window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningWindow {
    pub hwnd: isize,
    pub title: String,
    pub exe_path: String,
    pub aumid: Option<String>,
    pub is_active: bool,
    pub is_minimized: bool,
    pub is_flashing: bool,
    pub monitor_idx: usize,
}

/// Visual running indicator state rendered beneath a taskbar icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunIndicator {
    /// Pinned app with no open windows.
    None,
    /// Open in background or minimized (1 window).
    Running,
    /// Open in background or minimized (>1 window).
    RunningMulti,
    /// Currently foreground window.
    Active,
    /// Window requesting user attention.
    Flashing,
}

/// Unified taskbar app entry: a pinned app, an unpinned running app group, or both merged.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarEntry {
    /// Runtime key shared by rendering, hit testing, drag validation and menus.
    pub key: String,
    /// Friendly display name.
    pub name: String,
    /// Launch target (always valid for both pinned apps and synthesized running apps).
    pub target: AppTarget,
    /// Optional custom icon path if pinned with one.
    pub icon_path: Option<String>,
    /// True if present in `board.dock`.
    pub is_pinned: bool,
    /// Index in `board.dock` when `is_pinned == true`.
    pub pin_index: Option<usize>,
    /// Running windows belonging to this app (active window sorted first).
    pub windows: Vec<RunningWindow>,
    /// True if any attached window is currently foreground.
    pub is_active: bool,
    /// True if any attached window is flashing.
    pub is_flashing: bool,
}

impl TaskbarEntry {
    pub fn indicator(&self) -> RunIndicator {
        if self.is_flashing {
            RunIndicator::Flashing
        } else if self.is_active {
            RunIndicator::Active
        } else if self.windows.len() > 1 {
            RunIndicator::RunningMulti
        } else if !self.windows.is_empty() {
            RunIndicator::Running
        } else {
            RunIndicator::None
        }
    }

    /// Primary tooltip text: active/front window title if running, otherwise the app name.
    pub fn tooltip_title(&self) -> String {
        if let Some(w) = self.windows.first() {
            let trimmed = w.title.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        self.name.clone()
    }

    /// Optional secondary tooltip line (multi-window count, or app name when title differs).
    pub fn tooltip_subtitle(&self) -> Option<String> {
        if self.windows.len() > 1 {
            return Some(format!("{} — {} windows", self.name, self.windows.len()));
        }
        if let Some(w) = self.windows.first() {
            let title = w.title.trim();
            if !title.is_empty() && !title.eq_ignore_ascii_case(&self.name) {
                return Some(self.name.clone());
            }
        }
        None
    }

    /// Best fallback `HWND` for icon extraction if the exe/AUMID icon is missing.
    pub fn primary_hwnd(&self) -> Option<isize> {
        self.windows.first().map(|w| w.hwnd)
    }
}

/// Quick control actions on the Right System/Control Island.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemButton {
    EditDesktop,
    BackgroundStudio,
    Settings,
    Clock,
    ShowDesktop,
}

/// Clickable hit target inside the taskbar islands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskbarHit {
    HomeButton,
    AppSlot { index: usize, key: String },
    OverflowButton { hidden_count: usize },
    SystemBtn(SystemButton),
    MainIslandChrome,
    RightIslandChrome,
}

/// Right-click context menu action for the taskbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskbarMenuCmd {
    FocusWindow(isize),
    MinimizeWindow(isize),
    LaunchNewInstance(String),
    LaunchAsAdmin(String),
    PinToTaskbar(String),
    UnpinFromTaskbar(String),
    CloseWindow(isize),
    CloseAllWindows(String),
    ToggleEditDesktop,
    OpenBackgroundStudio,
    OpenSettings,
    ToggleShowDesktop,
    RestoreNativeShell,
    ExitSmoothDeck,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskbarMenuItem {
    pub label: String,
    pub cmd: TaskbarMenuCmd,
    pub destructive: bool,
    pub active_mark: bool,
    pub separator_before: bool,
}

/// Measured clock text widths (from `Shared::measure` on Windows or deterministic estimates in tests).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockMetrics {
    pub date_w: f32,
    pub time_w: f32,
    pub date_font: f32,
    pub time_font: f32,
}

impl ClockMetrics {
    /// Deterministic fallback estimate useful for Linux unit tests or before first font measurement.
    pub fn estimated(text_scale: f32, date_chars: usize, time_chars: usize) -> Self {
        let (date_font, time_font) = clock_font_sizes(text_scale);
        Self {
            date_w: (date_chars.max(1) as f32 * date_font * 0.62).ceil(),
            time_w: (time_chars.max(1) as f32 * time_font * 0.62).ceil(),
            date_font,
            time_font,
        }
    }
}

/// Exact DIP geometry of every visual element in the floating Glass Taskbar.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarLayout {
    pub screen_w: f32,
    pub screen_h: f32,
    pub text_scale: f32,
    pub bar_h: f32,
    pub radius: f32,
    pub icon_size: f32,
    /// Total height reserved at bottom of screen (work area + Desktop `bottom_inset`).
    pub reserved_bottom: f32,

    pub main_island: Rect,
    pub home_btn: Rect,
    /// X coordinate of the hairline divider after the Home button (when at least 1 app/overflow shows).
    pub home_divider_x: Option<f32>,
    /// Visible app slots in `main_island` (`app_slots.len() == visible_app_count <= entries.len()`).
    pub app_slots: Vec<Rect>,
    /// X coordinate of the hairline divider between pinned & unpinned running apps (when both exist).
    pub pin_divider_x: Option<f32>,
    /// Present when entries overflow the available width.
    pub overflow_btn: Option<Rect>,
    pub visible_app_count: usize,

    pub right_island: Rect,
    pub edit_btn: Rect,
    pub bg_btn: Rect,
    pub settings_btn: Rect,
    pub right_divider_x: f32,
    pub clock_btn: Rect,
    pub clock_date_rect: Rect,
    pub clock_time_rect: Rect,
    pub show_desktop_btn: Rect,
}

/// Returns `(date_font_size, clock_font_size)` from the shared `Typography` scale.
pub fn clock_font_sizes(text_scale: f32) -> (f32, f32) {
    let typo = Typography::from_text_scale(text_scale);
    (typo.taskbar_date_size, typo.taskbar_clock_size)
}

/// Floating glass island height in DIPs, gently expanding only when `text_scale` needs vertical clearance.
pub fn bar_height_dip(text_scale: f32) -> f32 {
    let (_, clock_font) = clock_font_sizes(text_scale);
    TASKBAR_BASE_HEIGHT
        .max((clock_font * 1.55 + 18.0).ceil())
        .min(62.0)
}

/// Single source of truth for bottom work-area reservation & Desktop `bottom_inset` in DIPs.
pub fn reserved_bottom_dip(text_scale: f32) -> f32 {
    bar_height_dip(text_scale) + TASKBAR_BOTTOM_MARGIN + TASKBAR_TOP_CLEARANCE
}

/// Extracts the normalized lowercase executable stem (without `.exe` or directory path).
pub fn normalize_exe_stem(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let fname = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    fname.strip_suffix(".exe").unwrap_or(&fname).to_string()
}

fn normalize_path(path: &str) -> String {
    path.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn normalize_aumid(aumid: &str) -> String {
    aumid.trim().to_ascii_lowercase()
}

fn is_app_frame_host(exe_path: &str) -> bool {
    normalize_exe_stem(exe_path) == "applicationframehost"
}

/// Canonical grouping key for an unpinned running window.
/// Guards `ApplicationFrameHost.exe` so distinct UWP apps never merge when AUMID is absent.
pub fn canonical_window_key(win: &RunningWindow) -> String {
    if let Some(ref aumid) = win.aumid {
        let a = normalize_aumid(aumid);
        if !a.is_empty() {
            return format!("aumid:{a}");
        }
    }
    if is_app_frame_host(&win.exe_path) {
        let t = win.title.trim().to_ascii_lowercase();
        if !t.is_empty() {
            return format!("uwp-title:{t}");
        }
        return format!("hwnd:{}", win.hwnd);
    }
    let p = normalize_path(&win.exe_path);
    if !p.is_empty() {
        return format!("exe:{p}");
    }
    format!("hwnd:{}", win.hwnd)
}

/// Curated Windows 11 ShellApp AUMID prefix -> executable stem aliases.
const SHELL_ALIASES: &[(&str, &[&str])] = &[
    ("microsoft.windows.explorer", &["explorer"]),
    ("msedge", &["msedge"]),
    ("microsoft.microsoftedge", &["msedge"]),
    ("chrome", &["chrome"]),
    ("google.chrome", &["chrome"]),
    ("firefox", &["firefox"]),
    ("microsoft.windowsterminal", &["windowsterminal", "wt"]),
    ("microsoft.visualstudiocode", &["code"]),
    ("microsoft.windowsnotepad", &["notepad"]),
    ("microsoft.paint", &["mspaint"]),
    ("microsoft.mspaint", &["mspaint"]),
    ("microsoft.windowscalculator", &["calculatorapp", "calc"]),
    ("windows.immersivecontrolpanel", &["systemsettings"]),
    ("microsoft.screensketch", &["snippingtool", "screensketch"]),
    ("spotifyab.spotifymusic", &["spotify"]),
    ("com.squirrel.discord.discord", &["discord"]),
    ("valve.steam", &["steam"]),
];

fn aumid_matches_stem(aumid_low: &str, win_stem: &str) -> bool {
    if aumid_low.is_empty() || win_stem.is_empty() {
        return false;
    }
    for &(prefix, stems) in SHELL_ALIASES {
        let prefix_hit = aumid_low
            .strip_prefix(prefix)
            .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(['_', '!', '.']));
        if prefix_hit && stems.contains(&win_stem) {
            return true;
        }
    }
    // Path-like Win32 AUMIDs such as `{1AC14E77-...}\notepad.exe`.
    if aumid_low.ends_with(".exe") {
        let stem = normalize_exe_stem(aumid_low);
        if !stem.is_empty() && stem == win_stem {
            return true;
        }
    }
    // Single-token Win32 AUMIDs such as `"Chrome"` or `"Code"`.
    !aumid_low.contains(['!', '_', '\\', '/', '.']) && aumid_low == win_stem
}

// Normalize once per pin and window in a refresh. A weak match must never
// take precedence over an exact identity later in the user's pin order.
#[derive(PartialEq)]
enum PinIdentity {
    Shell(String),
    Exe {
        path: String,
        stem: String,
        launch: Option<String>,
    },
    Other,
}

impl From<&AppItem> for PinIdentity {
    fn from(item: &AppItem) -> Self {
        match &item.target {
            AppTarget::Executable {
                path,
                args,
                workdir,
            } => Self::Exe {
                path: normalize_path(path),
                stem: normalize_exe_stem(path),
                launch: (!args.is_empty() || !workdir.is_empty()).then(|| item.dedup_key()),
            },
            AppTarget::ShellApp { aumid } => Self::Shell(normalize_aumid(aumid)),
            _ => Self::Other,
        }
    }
}

fn matched_pin(pins: &[PinIdentity], win: &RunningWindow) -> Option<usize> {
    if let Some(aumid) = win
        .aumid
        .as_deref()
        .map(normalize_aumid)
        .filter(|id| !id.is_empty())
    {
        if let Some(index) = pins
            .iter()
            .position(|pin| matches!(pin, PinIdentity::Shell(id) if id == &aumid))
        {
            return Some(index);
        }
    }
    // Shared UWP host paths cannot identify a particular application.
    let stem = normalize_exe_stem(&win.exe_path);
    if stem == "applicationframehost" || stem.is_empty() {
        return None;
    }
    let actual = normalize_path(&win.exe_path);
    let mut exact = pins
        .iter()
        .enumerate()
        .filter(|(_, pin)| matches!(pin, PinIdentity::Exe { path, .. } if path == &actual));
    if let Some((index, first)) = exact.next() {
        // A running window does not tell us the launch parameters. Keep
        // different profiles separate instead of routing focus/close actions
        // to an arbitrary pin. Equivalent aliases may share the first pin.
        return exact.all(|(_, pin)| pin == first).then_some(index);
    }

    // Support renamed installations and shell aliases only if unambiguous.
    let mut possible = pins.iter().enumerate().filter(|(_, pin)| match pin {
        PinIdentity::Exe { stem: pin_stem, .. } => pin_stem == &stem,
        PinIdentity::Shell(id) => aumid_matches_stem(id, &stem),
        PinIdentity::Other => false,
    });
    let (index, _) = possible.next()?;
    possible.next().is_none().then_some(index)
}

/// Whether an isolated pin can match this window. Use `merge_taskbar_entries`
/// to resolve competing identities across a complete set of pins.
pub fn matches_pinned(item: &AppItem, win: &RunningWindow) -> bool {
    matched_pin(&[PinIdentity::from(item)], win).is_some()
}

fn friendly_app_name(win: &RunningWindow) -> String {
    if is_app_frame_host(&win.exe_path) {
        let t = win.title.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    let stem = normalize_exe_stem(&win.exe_path);
    match stem.as_str() {
        "explorer" => return "File Explorer".into(),
        "msedge" => return "Microsoft Edge".into(),
        "chrome" => return "Google Chrome".into(),
        "firefox" => return "Firefox".into(),
        "code" => return "Visual Studio Code".into(),
        "windowsterminal" | "wt" => return "Windows Terminal".into(),
        "notepad" => return "Notepad".into(),
        "mspaint" => return "Paint".into(),
        "calculatorapp" | "calc" => return "Calculator".into(),
        "systemsettings" => return "Settings".into(),
        "spotify" => return "Spotify".into(),
        "discord" => return "Discord".into(),
        "steam" => return "Steam".into(),
        "" => {}
        other => {
            let mut chars = other.chars();
            if let Some(first) = chars.next() {
                return format!("{}{}", first.to_uppercase(), chars.as_str());
            }
        }
    }
    let t = win.title.trim();
    if !t.is_empty() {
        t.to_string()
    } else {
        "App".into()
    }
}

fn synthesized_target(win: &RunningWindow) -> AppTarget {
    if let Some(ref aumid) = win.aumid {
        let a = aumid.trim();
        if !a.is_empty() {
            return AppTarget::ShellApp {
                aumid: a.to_string(),
            };
        }
    }
    AppTarget::Executable {
        path: win.exe_path.clone(),
        args: String::new(),
        workdir: String::new(),
    }
}

/// Preserve ordinary IDs. Running group keys always contain a colon, so
/// reserve that namespace and disambiguate imported duplicates independently
/// of which windows happen to be open. Only identical copies need an ordinal.
fn pin_keys(pins: &[AppItem]) -> impl Iterator<Item = String> + '_ {
    let mut counts = HashMap::with_capacity(pins.len());
    for pin in pins {
        *counts.entry(pin.id.as_str()).or_insert(0usize) += 1;
    }
    let mut seen = HashMap::new();
    pins.iter().map(move |pin| {
        if !pin.id.is_empty() && !pin.id.contains(':') && counts[pin.id.as_str()] == 1 {
            return pin.id.clone();
        }
        // The hash only lives within this build. Ordinals also disambiguate
        // collisions, without embedding arguments or private paths in keys.
        let mut state = DefaultHasher::new();
        (
            &pin.id,
            &pin.name,
            &pin.target,
            &pin.icon_path,
            &pin.accent_hex,
        )
            .hash(&mut state);
        let hash = state.finish();
        let occurrence = seen.entry(hash).or_insert(0usize);
        *occurrence += 1;
        format!("pin:{hash:016x}:{occurrence}")
    })
}

/// Reject stale menu/drag actions if a refresh or another edit changed the pin.
pub fn resolve_pin(pinned: &[AppItem], entries: &[TaskbarEntry], key: &str) -> Option<usize> {
    let entry = entries.iter().find(|e| e.is_pinned && e.key == key)?;
    let index = entry.pin_index?;
    let pin = pinned.get(index)?;
    (pin.target == entry.target
        && pin.name == entry.name
        && pin.icon_path == entry.icon_path
        && pin_keys(pinned).nth(index)?.as_str() == key)
        .then_some(index)
}

/// Merge pinned `board.dock` apps with currently running windows, deduplicating matches
/// and preserving stable ordering for unpinned running apps across focus changes.
pub fn merge_taskbar_entries(
    pinned: &[AppItem],
    running: &[RunningWindow],
    prev_unpinned_order: &[String],
) -> Vec<TaskbarEntry> {
    let mut entries: Vec<TaskbarEntry> = pinned
        .iter()
        .enumerate()
        .zip(pin_keys(pinned))
        .map(|((i, item), key)| TaskbarEntry {
            key,
            name: item.name.clone(),
            target: item.target.clone(),
            icon_path: item.icon_path.clone(),
            is_pinned: true,
            pin_index: Some(i),
            windows: Vec::new(),
            is_active: false,
            is_flashing: false,
        })
        .collect();

    let mut unpinned_groups: HashMap<String, TaskbarEntry> = HashMap::new();
    let mut new_unpinned_keys: Vec<String> = Vec::new();

    let identities: Vec<_> = pinned.iter().map(PinIdentity::from).collect();
    for win in running {
        if let Some(pin_idx) = matched_pin(&identities, win) {
            let entry = &mut entries[pin_idx];
            entry.is_active |= win.is_active;
            entry.is_flashing |= win.is_flashing;
            entry.windows.push(win.clone());
        } else {
            let key = canonical_window_key(win);
            let group = unpinned_groups.entry(key.clone()).or_insert_with(|| {
                new_unpinned_keys.push(key.clone());
                TaskbarEntry {
                    key: key.clone(),
                    name: friendly_app_name(win),
                    target: synthesized_target(win),
                    icon_path: None,
                    is_pinned: false,
                    pin_index: None,
                    windows: Vec::new(),
                    is_active: false,
                    is_flashing: false,
                }
            });
            group.is_active |= win.is_active;
            group.is_flashing |= win.is_flashing;
            group.windows.push(win.clone());
        }
    }

    // Order unpinned groups stably: keep previously seen order first, then newly arrived apps.
    let mut ordered_unpinned: Vec<TaskbarEntry> = Vec::with_capacity(unpinned_groups.len());
    for key in prev_unpinned_order {
        if let Some(entry) = unpinned_groups.remove(key) {
            ordered_unpinned.push(entry);
        }
    }
    for key in new_unpinned_keys {
        if let Some(entry) = unpinned_groups.remove(&key) {
            ordered_unpinned.push(entry);
        }
    }

    entries.extend(ordered_unpinned);

    // Ensure the active window is always first within each entry's window list.
    for entry in &mut entries {
        if entry.windows.len() > 1 {
            entry
                .windows
                .sort_by_key(|w| (!w.is_active, w.is_minimized));
        }
    }

    entries
}

/// Computes the exact DIP geometry of the floating two-island Glass Taskbar.
pub fn compute_taskbar_layout(
    screen_w: f32,
    screen_h: f32,
    text_scale: f32,
    entries: &[TaskbarEntry],
    clock: ClockMetrics,
) -> TaskbarLayout {
    compute_taskbar_layout_with_spacing(screen_w, screen_h, text_scale, entries, clock, 100)
}

pub fn compute_taskbar_layout_with_spacing(
    screen_w: f32,
    screen_h: f32,
    text_scale: f32,
    entries: &[TaskbarEntry],
    clock: ClockMetrics,
    spacing_percent: u16,
) -> TaskbarLayout {
    let spacing = f32::from(spacing_percent.clamp(80, 125)) / 100.;
    // Scale the room around icons without shrinking their interactive targets.
    let slot_width = (TASKBAR_SLOT_WIDTH + (spacing - 1.) * 20.).round();
    let quick_gap = TASKBAR_QUICK_GAP * spacing;
    let screen_w = screen_w.max(MIN_VIEW_WIDTH);
    let screen_h = screen_h.max(MIN_VIEW_HEIGHT);
    let ts = text_scale.clamp(1.0, 2.25);
    let bar_h = bar_height_dip(ts);
    let radius = bar_h * 0.5;
    let icon_size = (bar_h - 18.0).clamp(28.0, 34.0);
    let reserved_bottom = reserved_bottom_dip(ts);
    let island_y = (screen_h - TASKBAR_BOTTOM_MARGIN - bar_h).round();

    // --- 1. Right System / Control Island (anchored to right edge) ---
    let quick_btn_h = (bar_h - 12.0).clamp(32.0, 40.0);
    let quick_y = island_y + (bar_h - quick_btn_h) * 0.5;
    let clock_pad_x = 10.0;
    let clock_gap = 7.0;
    let clock_w = (clock_pad_x * 2.0 + clock.date_w + clock_gap + clock.time_w).ceil();
    let right_w = (TASKBAR_RIGHT_PAD_X
        + TASKBAR_QUICK_BTN_W * 3.0
        + quick_gap * 2.0
        + TASKBAR_DIVIDER_SLOT
        + clock_w
        + 4.0
        + TASKBAR_SHOW_DESKTOP_W
        + TASKBAR_RIGHT_PAD_X)
        .min((screen_w * 0.52).max(240.0))
        .ceil();
    let right_x = (screen_w - TASKBAR_OUTER_MARGIN - right_w).max(TASKBAR_OUTER_MARGIN);
    let right_island = rect(right_x, island_y, right_w, bar_h);

    let mut rx = right_island.x + TASKBAR_RIGHT_PAD_X;
    let edit_btn = rect(rx, quick_y, TASKBAR_QUICK_BTN_W, quick_btn_h);
    rx += TASKBAR_QUICK_BTN_W + quick_gap;
    let bg_btn = rect(rx, quick_y, TASKBAR_QUICK_BTN_W, quick_btn_h);
    rx += TASKBAR_QUICK_BTN_W + quick_gap;
    let settings_btn = rect(rx, quick_y, TASKBAR_QUICK_BTN_W, quick_btn_h);
    rx += TASKBAR_QUICK_BTN_W;

    let right_divider_x = rx + TASKBAR_DIVIDER_SLOT * 0.5;
    rx += TASKBAR_DIVIDER_SLOT;

    let show_desktop_x =
        (right_island.right() - TASKBAR_RIGHT_PAD_X - TASKBAR_SHOW_DESKTOP_W).max(rx + 48.0);
    let avail_clock_w = (show_desktop_x - 4.0 - rx).max(40.0);
    let clock_btn = rect(rx, quick_y, avail_clock_w, quick_btn_h);
    // Keep measured clock strings intact. The full date remains available
    // in the clock tooltip even if the short date must be hidden.
    let show_date = clock_w <= avail_clock_w + 0.001;
    let actual_date_w = if show_date { clock.date_w } else { 0. };
    let pad = if show_date {
        clock_pad_x
    } else {
        ((avail_clock_w - clock.time_w) * 0.5).clamp(0., clock_pad_x)
    };
    let clock_date_rect = rect(clock_btn.x + pad, clock_btn.y, actual_date_w, clock_btn.h);
    let time_x = clock_date_rect.right() + if show_date { clock_gap } else { 0. };
    let clock_time_rect = rect(
        time_x,
        clock_btn.y,
        (clock_btn.right() - pad - time_x).max(0.0),
        clock_btn.h,
    );
    let show_desktop_btn = rect(
        show_desktop_x,
        quick_y,
        (right_island.right() - TASKBAR_RIGHT_PAD_X - show_desktop_x).max(24.0),
        quick_btn_h,
    );

    // --- 2. Main App Island (centered when space allows, nudged left before overflowing) ---
    let max_main_w = (right_island.x - TASKBAR_ISLAND_GAP - TASKBAR_OUTER_MARGIN)
        .max(TASKBAR_HOME_WIDTH + TASKBAR_PAD_X * 2.0);
    let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
    let total_entries = entries.len();

    let width_for = |visible: usize, has_overflow: bool| -> (f32, bool) {
        let mut w = TASKBAR_PAD_X * 2.0 + TASKBAR_HOME_WIDTH;
        let has_apps = visible > 0 || has_overflow;
        if has_apps {
            w += TASKBAR_DIVIDER_SLOT;
        }
        w += visible as f32 * slot_width;
        let has_pin_div = pinned_count > 0 && visible > pinned_count;
        if has_pin_div {
            w += TASKBAR_DIVIDER_SLOT;
        }
        if has_overflow {
            w += TASKBAR_OVERFLOW_WIDTH;
        }
        (w.round(), has_pin_div)
    };

    let (full_w, full_pin_div) = width_for(total_entries, false);
    let (visible_app_count, has_overflow, main_w, has_pin_div) = if full_w <= max_main_w {
        (total_entries, false, full_w, full_pin_div)
    } else {
        let mut vis = total_entries.saturating_sub(1);
        loop {
            let (cand_w, pin_div) = width_for(vis, true);
            if cand_w <= max_main_w || vis == 0 {
                break (vis, true, cand_w.min(max_main_w), pin_div);
            }
            vis -= 1;
        }
    };

    let ideal_x = ((screen_w - main_w) * 0.5).round();
    let max_x = (right_island.x - TASKBAR_ISLAND_GAP - main_w).max(TASKBAR_OUTER_MARGIN);
    let main_x = ideal_x.min(max_x).max(TASKBAR_OUTER_MARGIN);
    let main_island = rect(main_x, island_y, main_w, bar_h);

    let mut mx = main_island.x + TASKBAR_PAD_X;
    let home_btn = rect(mx, island_y, TASKBAR_HOME_WIDTH, bar_h);
    mx += TASKBAR_HOME_WIDTH;

    let home_divider_x = if visible_app_count > 0 || has_overflow {
        let dx = mx + TASKBAR_DIVIDER_SLOT * 0.5;
        mx += TASKBAR_DIVIDER_SLOT;
        Some(dx)
    } else {
        None
    };

    let mut app_slots = Vec::with_capacity(visible_app_count);
    let mut pin_divider_x = None;
    for i in 0..visible_app_count {
        if has_pin_div && i == pinned_count {
            pin_divider_x = Some(mx + TASKBAR_DIVIDER_SLOT * 0.5);
            mx += TASKBAR_DIVIDER_SLOT;
        }
        app_slots.push(rect(mx, island_y, slot_width, bar_h));
        mx += slot_width;
    }

    let overflow_btn = if has_overflow {
        Some(rect(mx, island_y, TASKBAR_OVERFLOW_WIDTH, bar_h))
    } else {
        None
    };

    TaskbarLayout {
        screen_w,
        screen_h,
        text_scale: ts,
        bar_h,
        radius,
        icon_size,
        reserved_bottom,
        main_island,
        home_btn,
        home_divider_x,
        app_slots,
        pin_divider_x,
        overflow_btn,
        visible_app_count,
        right_island,
        edit_btn,
        bg_btn,
        settings_btn,
        right_divider_x,
        clock_btn,
        clock_date_rect,
        clock_time_rect,
        show_desktop_btn,
    }
}

/// Hit-tests the floating Glass Taskbar using Fitts's Law (the bottom margin beneath each island
/// and the bottom-right screen corner map cleanly to the control directly above/left).
pub fn hit_test_taskbar(
    layout: &TaskbarLayout,
    entries: &[TaskbarEntry],
    pt_dip: (f32, f32),
) -> Option<TaskbarHit> {
    let (x, y) = pt_dip;

    // Main App Island (extended downward to screen bottom edge).
    let main_fitts = rect(
        layout.main_island.x,
        layout.main_island.y,
        layout.main_island.w,
        (layout.screen_h - layout.main_island.y).max(layout.main_island.h),
    );
    if main_fitts.contains(x, y) {
        if x >= layout.home_btn.x && x < layout.home_btn.right() {
            return Some(TaskbarHit::HomeButton);
        }
        for (i, slot) in layout.app_slots.iter().enumerate() {
            if x >= slot.x && x < slot.right() {
                if let Some(entry) = entries.get(i) {
                    return Some(TaskbarHit::AppSlot {
                        index: i,
                        key: entry.key.clone(),
                    });
                }
            }
        }
        if let Some(ov) = layout.overflow_btn {
            if x >= ov.x && x < ov.right() {
                let hidden = entries.len().saturating_sub(layout.visible_app_count);
                return Some(TaskbarHit::OverflowButton {
                    hidden_count: hidden,
                });
            }
        }
        return Some(TaskbarHit::MainIslandChrome);
    }

    // Right System / Control Island (extended downward AND rightward to screen corner for Fitts's Law).
    let right_fitts = rect(
        layout.right_island.x,
        layout.right_island.y,
        (layout.screen_w - layout.right_island.x).max(layout.right_island.w),
        (layout.screen_h - layout.right_island.y).max(layout.right_island.h),
    );
    if right_fitts.contains(x, y) {
        if x >= layout.edit_btn.x && x < layout.edit_btn.right() {
            return Some(TaskbarHit::SystemBtn(SystemButton::EditDesktop));
        }
        if x >= layout.bg_btn.x && x < layout.bg_btn.right() {
            return Some(TaskbarHit::SystemBtn(SystemButton::BackgroundStudio));
        }
        if x >= layout.settings_btn.x && x < layout.settings_btn.right() {
            return Some(TaskbarHit::SystemBtn(SystemButton::Settings));
        }
        if x >= layout.clock_btn.x && x < layout.clock_btn.right() {
            return Some(TaskbarHit::SystemBtn(SystemButton::Clock));
        }
        if x >= layout.show_desktop_btn.x {
            return Some(TaskbarHit::SystemBtn(SystemButton::ShowDesktop));
        }
        return Some(TaskbarHit::RightIslandChrome);
    }

    None
}

/// Computes floating glass tooltip position cleanly above an anchor rect, clearing `Lens` magnification.
pub fn tooltip_rect(
    layout: &TaskbarLayout,
    anchor: Rect,
    content_w: f32,
    content_h: f32,
    magnified: bool,
) -> Rect {
    let w = content_w.clamp(
        48.0,
        (layout.screen_w - TASKBAR_OUTER_MARGIN * 2.0).max(48.0),
    );
    let h = content_h.clamp(28.0, 96.0);
    let gap = if magnified { 18.0 } else { 10.0 };
    let x = (anchor.cx() - w * 0.5).clamp(
        TASKBAR_OUTER_MARGIN,
        (layout.screen_w - TASKBAR_OUTER_MARGIN - w).max(TASKBAR_OUTER_MARGIN),
    );
    let y = (layout.main_island.y - gap - h).max(TASKBAR_OUTER_MARGIN);
    rect(x.round(), y.round(), w.ceil(), h.ceil())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TaskbarListKind {
    Menu { label_width: f32 },
    Overflow,
}

/// A page of taskbar commands or hidden applications. All rectangles are
/// in monitor-local DIPs. Rows use absolute indices into the source list.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskbarList {
    pub area: Rect,
    pub page: ItemPage,
    pub footer: Option<Rect>,
    row_h: f32,
}

impl TaskbarList {
    pub fn new(
        bar: &TaskbarLayout,
        anchor_x: f32,
        len: usize,
        text_scale: f32,
        kind: TaskbarListKind,
        requested: usize,
    ) -> Self {
        let typo = Typography::from_text_scale(text_scale);
        let zoom = typo.text_scale - 1.;
        let font = typo.menu_text_size;
        let (width, row_h, limit) = match kind {
            TaskbarListKind::Menu { label_width } => {
                let min = (244. * (1. + zoom * 0.4)).round().clamp(244., 380.);
                (
                    (label_width + 46.).ceil().clamp(min, 400.),
                    (font * 1.65 + 10.).ceil().clamp(32., 54.),
                    12,
                )
            }
            TaskbarListKind::Overflow => (
                (264. * (1. + zoom * 0.35)).round().clamp(264., 380.),
                (font * 1.7 + 14.).ceil().clamp(36., 56.),
                10,
            ),
        };
        let w = width.min((bar.screen_w - 2. * TASKBAR_OUTER_MARGIN).floor());
        let x = (anchor_x - w / 2.).round().clamp(
            TASKBAR_OUTER_MARGIN,
            (bar.screen_w - TASKBAR_OUTER_MARGIN - w).floor(),
        );
        let bottom = (bar.main_island.y - 10.).floor();
        let space = bottom - TASKBAR_OUTER_MARGIN - 12.;
        let rows = |available: f32| ((available / row_h).floor().max(1.) as usize).min(limit);
        let paged = len > rows(space);
        let controls = if paged { 44. } else { 0. };
        let page = ItemPage::new(len, rows(space - controls), requested);
        let h = page.items.len().max(1) as f32 * row_h + 12. + controls;
        let area = rect(x, bottom - h, w, h);
        let footer = paged.then(|| rect(x + 6., bottom - 46., w - 12., 40.));
        Self {
            area,
            page,
            footer,
            row_h,
        }
    }

    pub fn row(&self, index: usize) -> Option<Rect> {
        self.page.items.contains(&index).then(|| {
            let offset = index - self.page.items.start;
            rect(
                self.area.x + 6.,
                self.area.y + 6. + offset as f32 * self.row_h,
                self.area.w - 12.,
                self.row_h,
            )
        })
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let local_y = y - self.area.y - 6.;
        if x < self.area.x + 6.
            || x >= self.area.right() - 6.
            || local_y < 0.
            || !x.is_finite()
            || !y.is_finite()
        {
            return None;
        }
        let offset = (local_y / self.row_h).floor() as usize;
        (offset < self.page.items.len()).then(|| self.page.items.start + offset)
    }
}

pub fn context_menu_rect(
    layout: &TaskbarLayout,
    anchor_x: f32,
    item_count: usize,
    text_scale: f32,
) -> Rect {
    TaskbarList::new(
        layout,
        anchor_x,
        item_count,
        text_scale,
        TaskbarListKind::Menu { label_width: 0. },
        0,
    )
    .area
}

/// Builds the right-click context menu items for a taskbar app slot.
pub fn build_item_context_menu(entry: &TaskbarEntry) -> Vec<TaskbarMenuItem> {
    let mut items = Vec::new();

    if entry.windows.is_empty() {
        items.push(TaskbarMenuItem {
            label: "Open".into(),
            cmd: TaskbarMenuCmd::LaunchNewInstance(entry.key.clone()),
            destructive: false,
            active_mark: false,
            separator_before: false,
        });
        items.push(TaskbarMenuItem {
            label: "Run as Administrator".into(),
            cmd: TaskbarMenuCmd::LaunchAsAdmin(entry.key.clone()),
            destructive: false,
            active_mark: false,
            separator_before: false,
        });
        if entry.is_pinned {
            items.push(TaskbarMenuItem {
                label: "Unpin from Taskbar".into(),
                cmd: TaskbarMenuCmd::UnpinFromTaskbar(entry.key.clone()),
                destructive: true,
                active_mark: false,
                separator_before: true,
            });
        }
        return items;
    }

    if entry.windows.len() > 1 {
        for w in &entry.windows {
            let label = if w.title.trim().is_empty() {
                entry.name.clone()
            } else {
                w.title.trim().to_string()
            };
            items.push(TaskbarMenuItem {
                label,
                cmd: TaskbarMenuCmd::FocusWindow(w.hwnd),
                destructive: false,
                active_mark: w.is_active,
                separator_before: false,
            });
        }
    } else if let Some(w) = entry.windows.first() {
        if w.is_active && !w.is_minimized {
            items.push(TaskbarMenuItem {
                label: "Minimize".into(),
                cmd: TaskbarMenuCmd::MinimizeWindow(w.hwnd),
                destructive: false,
                active_mark: false,
                separator_before: false,
            });
        } else {
            items.push(TaskbarMenuItem {
                label: "Focus Window".into(),
                cmd: TaskbarMenuCmd::FocusWindow(w.hwnd),
                destructive: false,
                active_mark: false,
                separator_before: false,
            });
        }
    }

    let sep_after_wins = entry.windows.len() > 1;
    items.push(TaskbarMenuItem {
        label: "New Window".into(),
        cmd: TaskbarMenuCmd::LaunchNewInstance(entry.key.clone()),
        destructive: false,
        active_mark: false,
        separator_before: sep_after_wins,
    });

    if entry.is_pinned {
        items.push(TaskbarMenuItem {
            label: "Unpin from Taskbar".into(),
            cmd: TaskbarMenuCmd::UnpinFromTaskbar(entry.key.clone()),
            destructive: false,
            active_mark: false,
            separator_before: false,
        });
    } else {
        items.push(TaskbarMenuItem {
            label: "Pin to Taskbar".into(),
            cmd: TaskbarMenuCmd::PinToTaskbar(entry.key.clone()),
            destructive: false,
            active_mark: false,
            separator_before: false,
        });
    }

    if entry.windows.len() > 1 {
        items.push(TaskbarMenuItem {
            label: format!("Close All ({}) Windows", entry.windows.len()),
            cmd: TaskbarMenuCmd::CloseAllWindows(entry.key.clone()),
            destructive: true,
            active_mark: false,
            separator_before: true,
        });
    } else if let Some(w) = entry.windows.first() {
        items.push(TaskbarMenuItem {
            label: "Close Window".into(),
            cmd: TaskbarMenuCmd::CloseWindow(w.hwnd),
            destructive: true,
            active_mark: false,
            separator_before: true,
        });
    }

    items
}

/// Builds the right-click context menu for taskbar chrome / Home button / Right Island.
pub fn build_chrome_context_menu(edit_mode: bool) -> Vec<TaskbarMenuItem> {
    vec![
        TaskbarMenuItem {
            label: if edit_mode {
                "Exit Edit Mode".into()
            } else {
                "Edit Desktop Layout".into()
            },
            cmd: TaskbarMenuCmd::ToggleEditDesktop,
            destructive: false,
            active_mark: edit_mode,
            separator_before: false,
        },
        TaskbarMenuItem {
            label: "Background Studio...".into(),
            cmd: TaskbarMenuCmd::OpenBackgroundStudio,
            destructive: false,
            active_mark: false,
            separator_before: false,
        },
        TaskbarMenuItem {
            label: "SmoothDeck Settings...".into(),
            cmd: TaskbarMenuCmd::OpenSettings,
            destructive: false,
            active_mark: false,
            separator_before: false,
        },
        TaskbarMenuItem {
            label: "Show Desktop".into(),
            cmd: TaskbarMenuCmd::ToggleShowDesktop,
            destructive: false,
            active_mark: false,
            separator_before: false,
        },
        TaskbarMenuItem {
            label: "Restore Native Desktop & Taskbar".into(),
            cmd: TaskbarMenuCmd::RestoreNativeShell,
            destructive: false,
            active_mark: false,
            separator_before: true,
        },
        TaskbarMenuItem {
            label: "Exit SmoothDeck".into(),
            cmd: TaskbarMenuCmd::ExitSmoothDeck,
            destructive: true,
            active_mark: false,
            separator_before: false,
        },
    ]
}

/// Returns `(rect_dip, corner_radius_dip)` regions to cut into the taskbar `input` HWND.
/// Extends islands to bottom/right screen edges for Fitts's Law while excluding hover tooltips
/// so tooltips remain 100% click-through.
pub fn input_regions_dip(
    layout: &TaskbarLayout,
    menu_rect: Option<Rect>,
    overflow_rect: Option<Rect>,
) -> Vec<(Rect, f32)> {
    let mut regions = Vec::with_capacity(4);
    regions.push((
        rect(
            layout.main_island.x,
            layout.main_island.y,
            layout.main_island.w,
            (layout.screen_h - layout.main_island.y).max(layout.main_island.h),
        ),
        layout.radius,
    ));
    regions.push((
        rect(
            layout.right_island.x,
            layout.right_island.y,
            (layout.screen_w - layout.right_island.x).max(layout.right_island.w),
            (layout.screen_h - layout.right_island.y).max(layout.right_island.h),
        ),
        layout.radius,
    ));
    if let Some(m) = menu_rect {
        regions.push((m, 14.0));
    }
    if let Some(ov) = overflow_rect {
        regions.push((ov, 14.0));
    }
    regions
}
