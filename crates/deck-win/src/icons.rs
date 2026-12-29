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
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_ICON_READY: u32 = WM_APP + 20;
const ICON_SIZE_PX: u32 = 160;

struct IconReq {
    request_id: u64,
    cache_key: String,
    target: AppTarget,
    custom_icon: Option<String>,
    fallback_hwnd: Option<isize>,
    disk_path: Option<PathBuf>,
}

struct IconResp {
    request_id: u64,
    cache_key: String,
    pixels: Option<Pixels>,
}

pub struct IconStore {
    cache: HashMap<String, Rc<Bitmap>>,
    versions: HashMap<String, u64>,
    next_ver: u64,
    pending: HashMap<String, u64>,
    transient: HashMap<isize, String>,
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
                if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
                    return;
                }
                while let Ok(req) = req_rx.recv() {
                    let pixels = extract_icon_for_req(&req);
                    if res_tx
                        .send(IconResp {
                            request_id: req.request_id,
                            cache_key: req.cache_key,
                            pixels,
                        })
                        .is_err()
                    {
                        break;
                    }
                    // Coalesce bursts of finished icons into a single UI wake message.
                    if !wake_worker.swap(true, Ordering::AcqRel)
                        && PostMessageW(Some(hwnd(host_hwnd)), WM_ICON_READY, WPARAM(0), LPARAM(0))
                            .is_err()
                    {
                        wake_worker.store(false, Ordering::Release);
                    }
                }
                CoUninitialize();
            })
            .ok();

        Self {
            cache: HashMap::new(),
            versions: HashMap::new(),
            next_ver: 1,
            transient: HashMap::new(),
            pending: HashMap::new(),
            missing: HashSet::new(),
            hwnd_tried: HashSet::new(),
            wake_posted,
            tx: req_tx,
            rx: res_rx,
        }
    }

    /// A live HWND is a temporary fallback for unidentifiable hosted apps.
    /// Once a window disappears, an eventual reuse of its numeric handle
    /// must start with neither the previous bitmap nor a cached failure.
    pub fn retain_windows(&mut self, windows: impl Iterator<Item = isize>) {
        if self.transient.is_empty() {
            return;
        }
        let live: HashSet<_> = windows.collect();
        self.transient.retain(|hwnd, key| {
            if live.contains(hwnd) {
                return true;
            }
            self.cache.remove(key);
            self.versions.remove(key);
            self.pending.remove(key);
            self.missing.remove(key);
            self.hwnd_tried.remove(key);
            false
        });
    }

    /// The numeric HWND can stay live across two enumerations while its
    /// owner changes. Keep the transient key until the next actual removal
    /// so a new paint version also retries failed and pending lookups.
    pub fn invalidate_window(&mut self, hwnd: isize) -> bool {
        let Some(key) = self.transient.get(&hwnd).cloned() else {
            return false;
        };
        self.invalidate_key(key);
        true
    }

    pub fn invalidate(&mut self, item: &AppItem) {
        self.invalidate_key(item_cache_key(item));
    }

    fn invalidate_key(&mut self, key: String) {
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
        if self.pending.contains_key(&key) {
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
        if let Some(hwnd) = fallback_hwnd {
            self.hwnd_tried.insert(key.clone());
            if is_transient_hwnd_key(&key) {
                self.transient.insert(hwnd, key.clone());
            }
        }
        let disk_path = if custom_icon.is_none() && !is_transient_hwnd_key(&key) {
            let disk_name = format!("{}.png", fnv1a_hex(&target.dedup_key()));
            Some(icons_dir().join(disk_name))
        } else {
            None
        };
        // Invalidation may be followed immediately by a new request with the
        // same key. Never let the previous reply complete that new request.
        self.next_ver += 1;
        let request_id = self.next_ver;
        let request = IconReq {
            request_id,
            cache_key: key.clone(),
            target: target.clone(),
            custom_icon: custom_icon.map(str::to_string),
            fallback_hwnd,
            disk_path,
        };
        if self.tx.send(request).is_ok() {
            self.pending.insert(key, request_id);
        } else {
            self.missing.insert(key);
        }
        None
    }

    /// Drain newly loaded icons. Returns true if any new icon became available.
    pub fn poll(&mut self) -> bool {
        self.wake_posted.store(false, Ordering::Release);
        let mut changed = false;
        loop {
            let resp = match self.rx.try_recv() {
                Ok(response) => response,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.missing
                        .extend(self.pending.drain().map(|(key, _)| key));
                    break;
                }
            };
            if self.pending.get(&resp.cache_key) != Some(&resp.request_id) {
                continue;
            }
            self.pending.remove(&resp.cache_key);
            if let Some(px) = resp.pixels {
                if px.icon_stride().is_some() {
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
    let prefer_hwnd = is_transient_hwnd_key(&req.cache_key);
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

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (IconStore, Receiver<IconReq>, Sender<IconResp>) {
        let (tx, requests) = channel();
        let (responses, rx) = channel();
        let store = IconStore {
            cache: HashMap::new(),
            versions: HashMap::new(),
            next_ver: 1,
            transient: HashMap::new(),
            pending: Default::default(),
            missing: HashSet::new(),
            hwnd_tried: HashSet::new(),
            wake_posted: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
        };
        (store, requests, responses)
    }

    fn item() -> AppItem {
        AppItem {
            id: "app".into(),
            name: "Name".into(),
            target: AppTarget::ShellApp {
                aumid: "fake".into(),
            },
            icon_path: Some("test.ico".into()),
            accent_hex: None,
        }
    }

    fn response(req: IconReq, value: Option<u8>) -> IconResp {
        IconResp {
            request_id: req.request_id,
            cache_key: req.cache_key,
            pixels: value.map(|v| Pixels {
                w: 1,
                h: 1,
                bgra: vec![v, v, v, 255],
            }),
        }
    }

    #[test]
    fn old_success_or_failure_cannot_finish_a_replacement_request() {
        for stale in [Some(12), None] {
            let (mut store, requests, responses) = setup();
            let app = item();
            assert!(store.get(&app).is_none());
            let old = requests.try_recv().unwrap();
            store.invalidate(&app);
            let revision = store.icon_version(&app);
            assert!(store.get(&app).is_none());
            let replacement = requests.try_recv().unwrap();
            responses.send(response(old, stale)).unwrap();
            assert!(!store.poll());
            assert_eq!(store.pending.len(), 1);
            assert!(store.missing.is_empty());
            assert_eq!(store.icon_version(&app), revision);
            assert!(store.get(&app).is_none());
            assert!(requests.try_recv().is_err());
            responses.send(response(replacement, Some(42))).unwrap();
            assert!(store.poll());
            assert!(store.pending.is_empty());
            assert!(store.icon_version(&app) > revision);
            assert_eq!(store.get(&app).unwrap().bgra[0], 42);
        }
    }

    #[test]
    fn disconnected_worker_cannot_leave_an_unfinishable_request() {
        let (mut store, requests, _) = setup();
        drop(requests);
        assert!(store.get(&item()).is_none());
        assert!(store.pending.is_empty());
    }

    #[test]
    fn invalid_worker_dimensions_do_not_overflow_or_install_a_bitmap() {
        let (mut store, requests, responses) = setup();
        let app = item();
        assert!(store.get(&app).is_none());
        let mut result = response(requests.try_recv().unwrap(), Some(1));
        result.pixels.as_mut().unwrap().w = u32::MAX;
        responses.send(result).unwrap();
        assert!(!store.poll());
        assert!(store.pending.is_empty());
        assert!(store.cache.is_empty());
    }

    #[test]
    fn a_late_response_cannot_revive_an_invalidated_or_completed_image() {
        let (mut store, requests, responses) = setup();
        let app = item();
        store.get(&app);
        let old = requests.try_recv().unwrap();
        store.invalidate(&app);
        store.get(&app);
        let replacement = requests.try_recv().unwrap();
        responses.send(response(replacement, Some(17))).unwrap();
        responses.send(response(old, Some(53))).unwrap();
        assert!(store.poll());
        assert_eq!(store.get(&app).unwrap().bgra[0], 17);
        store.invalidate(&app);
        store.get(&app);
        drop(responses);
        assert!(!store.poll());
        assert!(store.pending.is_empty());
        assert_eq!(store.missing.len(), 1);
    }

    #[test]
    fn a_custom_icon_is_never_classified_as_a_transient_uwp_handle() {
        let target = AppTarget::Executable {
            path: "ApplicationFrameHost.exe".into(),
            args: String::new(),
            workdir: String::new(),
        };
        let normal = target_cache_key(&target, None, Some(12));
        assert!(is_transient_hwnd_key(&normal));
        let custom = target_cache_key(&target, Some("custom.ico"), Some(12));
        assert!(!is_transient_hwnd_key(&custom));
        assert_eq!(custom, target_cache_key(&target, Some("custom.ico"), None));
    }

    fn hosted() -> AppTarget {
        AppTarget::Executable {
            path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
            args: String::new(),
            workdir: String::new(),
        }
    }

    #[test]
    fn closing_transient_windows_releases_pixels_failures_and_requests_but_not_custom_icons() {
        let (mut store, requests, responses) = setup();
        let pinned = item();
        let target = hosted();
        store.get(&pinned);
        responses
            .send(response(requests.try_recv().unwrap(), Some(7)))
            .unwrap();
        for window in 1..=1200 {
            store.get_for_target(&target, None, Some(window));
            let req = requests.try_recv().unwrap();
            assert!(req.disk_path.is_none());
            match window % 3 {
                1 => responses.send(response(req, Some(42))).unwrap(),
                2 => responses.send(response(req, None)).unwrap(),
                _ => {}
            }
        }
        assert!(store.poll());
        assert_eq!(store.cache.len(), 401);
        assert_eq!(store.missing.len(), 400);
        assert_eq!(store.pending.len(), 400);
        store.retain_windows([1, 2, 3].into_iter());
        assert_eq!(store.cache.len(), 2);
        assert_eq!(store.pending.len(), 1);
        assert_eq!(store.missing.len(), 1);
        assert_eq!(store.hwnd_tried.len(), 3);
        assert_eq!(store.versions.len(), 2);
        assert_eq!(
            store.get_for_target(&target, None, Some(1)).unwrap().bgra[0],
            42
        );
        store.retain_windows(std::iter::empty());
        assert!(
            store.pending.is_empty() && store.hwnd_tried.is_empty() && store.missing.is_empty()
        );
        assert_eq!(store.versions.len(), 1);
        assert_eq!(store.cache.len(), 1);
        assert_eq!(store.get(&pinned).unwrap().bgra[0], 7);
    }

    #[test]
    fn replacing_the_owner_without_a_gap_retries_pending_missing_and_ready_handles() {
        let (mut store, requests, responses) = setup();
        let target = hosted();
        let lookup = |s: &mut IconStore| s.get_for_target(&target, None, Some(8));
        let version = |s: &IconStore| s.icon_version_for_target(&target, None, Some(8));
        assert!(lookup(&mut store).is_none());
        let old = requests.try_recv().unwrap();
        assert!(store.invalidate_window(8));
        assert!(version(&store) > 0);
        assert!(lookup(&mut store).is_none());
        let new = requests.try_recv().unwrap();
        responses.send(response(old, Some(41))).unwrap();
        responses.send(response(new, None)).unwrap();
        assert!(!store.poll());
        assert!(lookup(&mut store).is_none());
        assert!(requests.try_recv().is_err());
        let missing = version(&store);
        assert!(store.invalidate_window(8));
        assert!(version(&store) > missing);
        assert!(lookup(&mut store).is_none());
        responses
            .send(response(requests.try_recv().unwrap(), Some(73)))
            .unwrap();
        assert!(store.poll());
        assert_eq!(lookup(&mut store).unwrap().bgra[0], 73);
        let ready = version(&store);
        assert!(!store.invalidate_window(12));
        assert_eq!(version(&store), ready);
        assert!(store.invalidate_window(8));
        assert!(version(&store) > ready);
        assert!(lookup(&mut store).is_none());
        assert!(requests.try_recv().is_ok());
        store.retain_windows(std::iter::empty());
        assert_eq!(version(&store), 0);
        assert!(store.transient.is_empty());
    }

    #[test]
    fn reused_handle_ignores_a_previous_occupants_response_and_retries_a_failed_lookup() {
        let (mut store, requests, responses) = setup();
        let target = hosted();
        let lookup = |s: &mut IconStore| s.get_for_target(&target, None, Some(82));
        assert!(lookup(&mut store).is_none());
        let old = requests.try_recv().unwrap();
        store.retain_windows([20].into_iter());
        assert!(lookup(&mut store).is_none());
        let current = requests.try_recv().unwrap();
        responses.send(response(old, Some(1))).unwrap();
        responses.send(response(current, None)).unwrap();
        assert!(!store.poll());
        assert!(lookup(&mut store).is_none());
        assert!(requests.try_recv().is_err());
        store.retain_windows(std::iter::empty());
        assert!(lookup(&mut store).is_none());
        responses
            .send(response(requests.try_recv().unwrap(), Some(2)))
            .unwrap();
        assert!(store.poll());
        assert_eq!(lookup(&mut store).unwrap().bgra[0], 2);
    }
}
