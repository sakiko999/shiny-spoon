use crate::apps::{extract_app_icon, extract_hwnd_icon, load_image_wic, save_png_wic, Pixels};
use crate::win_util::{hwnd, icons_dir};
use deck_core::model::{AppItem, AppTarget};
use deck_core::taskbar::normalize_exe_stem;
use smooth_compose::Bitmap;
use smooth_shapes::color::Color;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_ICON_READY: u32 = WM_APP + 20;
const ICON_SIZE_PX: u32 = 160;

struct IconReq {
    cache_key: String,
    target: AppTarget,
    custom_icon: Option<String>,
    fallback_hwnd: Option<isize>,
    disk_path: Option<PathBuf>,
}

struct IconResp {
    cache_key: String,
    pixels: Option<Pixels>,
}

pub struct IconStore {
    cache: HashMap<String, Rc<Bitmap>>,
    versions: HashMap<String, u64>,
    next_ver: u64,
    pending: HashSet<String>,
    missing: HashSet<String>,
    hwnd_tried: HashSet<String>,
    wake_posted: Arc<AtomicBool>,
    tx: Sender<IconReq>,
    rx: Receiver<IconResp>,
}

impl IconStore {
    pub fn new(host_hwnd: isize) -> Self {
        let (req_tx, req_rx) = channel::<IconReq>();
        let (res_tx, res_rx) = channel::<IconResp>();
        let wake_posted = Arc::new(AtomicBool::new(false));
        let wake_worker = wake_posted.clone();
        let dir = icons_dir();
        let _ = std::fs::create_dir_all(&dir);

        std::thread::Builder::new()
            .name("smoothdeck-icons".into())
            .spawn(move || unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                while let Ok(req) = req_rx.recv() {
                    let pixels = extract_icon_for_req(&req);
                    let _ = res_tx.send(IconResp {
                        cache_key: req.cache_key,
                        pixels,
                    });
                    // Coalesce bursts of finished icons into a single UI wake message.
                    if !wake_worker.swap(true, Ordering::AcqRel) {
                        let _ = PostMessageW(
                            Some(hwnd(host_hwnd)),
                            WM_ICON_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                CoUninitialize();
            })
            .ok();

        Self {
            cache: HashMap::new(),
            versions: HashMap::new(),
            next_ver: 1,
            pending: HashSet::new(),
            missing: HashSet::new(),
            hwnd_tried: HashSet::new(),
            wake_posted,
            tx: req_tx,
            rx: res_rx,
        }
    }

    pub fn invalidate(&mut self, item: &AppItem) {
        let key = item_cache_key(item);
        self.cache.remove(&key);
        self.pending.remove(&key);
        self.missing.remove(&key);
        self.hwnd_tried.remove(&key);
        self.next_ver += 1;
        self.versions.insert(key, self.next_ver);
    }

    /// Monotonic version number for dirty-checking per-tile icon repaints.
    pub fn icon_version(&self, item: &AppItem) -> u64 {
        self.icon_version_for_target(&item.target, item.icon_path.as_deref(), None)
    }

    /// Monotonic version number for a taskbar or running-window target icon.
    pub fn icon_version_for_target(
        &self,
        target: &AppTarget,
        custom_icon: Option<&str>,
        fallback_hwnd: Option<isize>,
    ) -> u64 {
        let key = target_cache_key(target, custom_icon, fallback_hwnd);
        self.versions.get(&key).copied().unwrap_or(0)
    }

    /// Returns cached bitmap if ready, otherwise enqueues background extraction.
    pub fn get(&mut self, item: &AppItem) -> Option<Rc<Bitmap>> {
        self.get_for_target(&item.target, item.icon_path.as_deref(), None)
    }

    /// Returns cached bitmap for an arbitrary `AppTarget` (optionally falling back to `fallback_hwnd`'s
    /// live window icon via `WM_GETICON` / `GetClassLongPtrW`), sharing cache entries with pinned items.
    pub fn get_for_target(
        &mut self,
        target: &AppTarget,
        custom_icon: Option<&str>,
        fallback_hwnd: Option<isize>,
    ) -> Option<Rc<Bitmap>> {
        let key = target_cache_key(target, custom_icon, fallback_hwnd);
        if let Some(bmp) = self.cache.get(&key) {
            return Some(bmp.clone());
        }
        if self.pending.contains(&key) {
            return None;
        }
        if self.missing.contains(&key) {
            // If an earlier target-only lookup failed, allow one retry once a live HWND is available.
            if fallback_hwnd.is_some() && !self.hwnd_tried.contains(&key) {
                self.missing.remove(&key);
            } else {
                return None;
            }
        }
        if fallback_hwnd.is_some() {
            self.hwnd_tried.insert(key.clone());
        }
        let disk_path = if custom_icon.is_none() && !is_transient_hwnd_key(&key) {
            let disk_name = format!("{}.png", fnv1a_hex(&target.dedup_key()));
            Some(icons_dir().join(disk_name))
        } else {
            None
        };
        self.pending.insert(key.clone());
        let _ = self.tx.send(IconReq {
            cache_key: key,
            target: target.clone(),
            custom_icon: custom_icon.map(str::to_string),
            fallback_hwnd,
            disk_path,
        });
        None
    }

    /// Drain newly loaded icons. Returns true if any new icon became available.
    pub fn poll(&mut self) -> bool {
        self.wake_posted.store(false, Ordering::Release);
        let mut changed = false;
        while let Ok(resp) = self.rx.try_recv() {
            self.pending.remove(&resp.cache_key);
            if let Some(px) = resp.pixels {
                if px.w > 0 && px.h > 0 && px.bgra.len() == (px.w * px.h * 4) as usize {
                    self.cache
                        .insert(resp.cache_key.clone(), Bitmap::new(px.w, px.h, px.bgra));
                    self.next_ver += 1;
                    self.versions.insert(resp.cache_key, self.next_ver);
                    changed = true;
                    continue;
                }
            }
            self.missing.insert(resp.cache_key);
        }
        changed
    }
}

fn extract_icon_for_req(req: &IconReq) -> Option<Pixels> {
    // For UWP windows without AUMID (ApplicationFrameHost.exe or empty exe), prefer the live HWND icon first.
    let prefer_hwnd = req.fallback_hwnd.is_some() && needs_hwnd_icon_first(&req.target);
    if prefer_hwnd {
        if let Some(px) = req
            .fallback_hwnd
            .and_then(|h| extract_hwnd_icon(h, ICON_SIZE_PX))
        {
            return Some(px);
        }
    }

    if let Some(ref disk_path) = req.disk_path {
        if disk_path.is_file() {
            if let Some(px) = load_image_wic(&disk_path.to_string_lossy(), ICON_SIZE_PX) {
                return Some(px);
            }
        }
    }

    let got = extract_app_icon(&req.target, req.custom_icon.as_deref(), ICON_SIZE_PX);
    if let Some(ref p) = got {
        if let Some(ref disk_path) = req.disk_path {
            save_png_wic(disk_path, p);
        }
        return got;
    }

    if !prefer_hwnd {
        if let Some(px) = req
            .fallback_hwnd
            .and_then(|h| extract_hwnd_icon(h, ICON_SIZE_PX))
        {
            return Some(px);
        }
    }
    None
}

fn needs_hwnd_icon_first(target: &AppTarget) -> bool {
    match target {
        AppTarget::Executable { path, .. } => {
            let stem = normalize_exe_stem(path);
            stem.is_empty() || stem == "applicationframehost"
        }
        _ => false,
    }
}

fn is_transient_hwnd_key(key: &str) -> bool {
    key.starts_with("hwnd:")
}

fn item_cache_key(item: &AppItem) -> String {
    target_cache_key(&item.target, item.icon_path.as_deref(), None)
}

fn target_cache_key(
    target: &AppTarget,
    custom_icon: Option<&str>,
    fallback_hwnd: Option<isize>,
) -> String {
    if let Some(p) = custom_icon {
        return format!("{}|icon:{p}", target.dedup_key());
    }
    if needs_hwnd_icon_first(target) {
        if let Some(h) = fallback_hwnd {
            return format!("hwnd:{h}");
        }
    }
    target.dedup_key()
}

fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Deterministic pleasing gradient pair for placeholder/URL squircle tiles.
pub fn monogram_colors(name: &str) -> (Color, Color) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let hue = (h % 360) as f32;
    (
        Color::from_hsl(hue, 0.72, 0.58),
        Color::from_hsl((hue + 38.0) % 360.0, 0.78, 0.42),
    )
}
