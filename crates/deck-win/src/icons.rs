use crate::apps::{extract_app_icon, load_image_wic, save_png_wic, Pixels};
use crate::win_util::{hwnd, icons_dir};
use deck_core::model::{AppItem, AppTarget};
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
    disk_path: PathBuf,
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
                    let pixels = if req.custom_icon.is_none() && req.disk_path.is_file() {
                        load_image_wic(&req.disk_path.to_string_lossy(), ICON_SIZE_PX)
                    } else {
                        let got = extract_app_icon(&req.target, req.custom_icon.as_deref(), ICON_SIZE_PX);
                        if req.custom_icon.is_none() {
                            if let Some(ref p) = got {
                                save_png_wic(&req.disk_path, p);
                            }
                        }
                        got
                    };
                    let _ = res_tx.send(IconResp {
                        cache_key: req.cache_key,
                        pixels,
                    });
                    // Coalesce bursts of finished icons into a single UI wake message.
                    if !wake_worker.swap(true, Ordering::AcqRel) {
                        let _ = PostMessageW(Some(hwnd(host_hwnd)), WM_ICON_READY, WPARAM(0), LPARAM(0));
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
        self.next_ver += 1;
        self.versions.insert(key, self.next_ver);
    }

    /// Monotonic version number for dirty-checking per-tile icon repaints.
    pub fn icon_version(&self, item: &AppItem) -> u64 {
        let key = item_cache_key(item);
        self.versions.get(&key).copied().unwrap_or(0)
    }

    /// Returns cached bitmap if ready, otherwise enqueues background extraction.
    pub fn get(&mut self, item: &AppItem) -> Option<Rc<Bitmap>> {
        let key = item_cache_key(item);
        if let Some(bmp) = self.cache.get(&key) {
            return Some(bmp.clone());
        }
        if self.missing.contains(&key) || self.pending.contains(&key) {
            return None;
        }
        let disk_name = format!("{}.png", fnv1a_hex(&item.target.dedup_key()));
        let disk_path = icons_dir().join(disk_name);
        self.pending.insert(key.clone());
        let _ = self.tx.send(IconReq {
            cache_key: key,
            target: item.target.clone(),
            custom_icon: item.icon_path.clone(),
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

fn item_cache_key(item: &AppItem) -> String {
    match &item.icon_path {
        Some(p) => format!("{}|icon:{p}", item.target.dedup_key()),
        None => item.target.dedup_key(),
    }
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
