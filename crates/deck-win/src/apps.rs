use crate::win_util::{hwnd, take_pwstr};
use deck_core::model::{make_id, AppItem, AppTarget};
use std::path::Path;
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::EnhancedStorage::{PKEY_Link_Arguments, PKEY_Link_TargetParsingPath};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetKnownFolderItem,
    ShellExecuteW, ShellLink, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetClassLongPtrW, GetIconInfo, SendMessageTimeoutW, DI_NORMAL, GCLP_HICON,
    GCLP_HICONSM, HICON, ICONINFO, ICON_BIG, ICON_SMALL, ICON_SMALL2, SMTO_ABORTIFHUNG,
    SW_SHOWNORMAL, WM_GETICON,
};

/// Premultiplied BGRA pixels.
#[derive(Clone)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

// WIC backgrounds are scaled to 2560. Shell icons can be returned larger
// than requested (SIIGBF_BIGGERSIZEOK), so allow up to 4 MiB per native icon.
const MAX_IMAGE_EDGE: u32 = 2560;
const MAX_ICON_EDGE: u32 = 1024;

fn bgra_layout(width: u32, height: u32, limit: u32) -> Option<(u32, usize)> {
    if width == 0 || height == 0 || width.max(height) > limit {
        return None;
    }
    let stride = width.checked_mul(4)?;
    Some((stride, stride.checked_mul(height)? as usize))
}

impl Pixels {
    pub(crate) fn icon_stride(&self) -> Option<u32> {
        let (stride, len) = bgra_layout(self.w, self.h, MAX_ICON_EDGE)?;
        (len == self.bgra.len()).then_some(stride)
    }
}

fn prop_string(item: &IShellItem2, key: &PROPERTYKEY) -> String {
    unsafe { item.GetString(key).map(take_pwstr).unwrap_or_default() }
}

/// Enumerate all installed apps from Windows 11 `shell:AppsFolder`.
pub fn discover_installed_apps() -> Vec<AppItem> {
    let read = || -> windows::core::Result<Vec<AppItem>> {
        unsafe {
            let folder: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut out = Vec::new();
            loop {
                let mut one = [None];
                let mut n = 0u32;
                if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 {
                    break;
                }
                let Some(item) = one[0].take() else { break };
                let Ok(aumid_pw) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) else {
                    continue;
                };
                let Ok(name_pw) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else {
                    continue;
                };
                let aumid = take_pwstr(aumid_pw);
                let name = take_pwstr(name_pw);
                if aumid.is_empty() || name.is_empty() {
                    continue;
                }

                let item2 = item.cast::<IShellItem2>().ok();
                let target_path = item2
                    .as_ref()
                    .map(|i| prop_string(i, &PKEY_Link_TargetParsingPath))
                    .unwrap_or_default();
                let args = item2
                    .as_ref()
                    .map(|i| prop_string(i, &PKEY_Link_Arguments))
                    .unwrap_or_default();
                let _ = args;

                let low = target_path.to_lowercase();
                let low_id = aumid.to_lowercase();
                if low.starts_with("http")
                    || low_id.starts_with("http")
                    || [".url", ".chm", ".txt", ".pdf", ".html", ".htm", ".rtf"]
                        .iter()
                        .any(|ext| low.ends_with(ext))
                {
                    continue;
                }

                let id = make_id("app", &aumid);
                out.push(AppItem {
                    id,
                    name,
                    target: AppTarget::ShellApp { aumid },
                    icon_path: None,
                    accent_hex: None,
                });
            }
            out.sort_by_key(|a| a.name.to_lowercase());
            Ok(out)
        }
    };
    read().unwrap_or_default()
}

pub fn wic() -> windows::core::Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Decode any image file via WIC into premultiplied BGRA pixels scaled so longest edge <= `max_dim`.
pub fn load_image_wic(path: &str, max_dim: u32) -> Option<Pixels> {
    unsafe {
        let f = wic().ok()?;
        let dec = f
            .CreateDecoderFromFilename(
                &HSTRING::from(path),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame_count = dec.GetFrameCount().ok()?.min(16);
        let mut best: Option<(
            u32,
            windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode,
        )> = None;
        for i in 0..frame_count {
            let Ok(fr) = dec.GetFrame(i) else { continue };
            let (mut w, mut h) = (0u32, 0u32);
            if fr.GetSize(&mut w, &mut h).is_ok() && best.as_ref().is_none_or(|b| w > b.0) {
                best = Some((w, fr));
            }
        }
        let (_, fr) = best?;
        let (mut w, mut h) = (0u32, 0u32);
        fr.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let mut src: windows::Win32::Graphics::Imaging::IWICBitmapSource = fr.cast().ok()?;
        if max_dim > 0 && w.max(h) > max_dim {
            let k = max_dim as f64 / w.max(h) as f64;
            w = ((w as f64 * k) as u32).max(1);
            h = ((h as f64 * k) as u32).max(1);
            let scaler = f.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&src, w, h, WICBitmapInterpolationModeFant)
                .ok()?;
            src = scaler.cast().ok()?;
        }
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(
            &src,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let (stride, bytes) = bgra_layout(w, h, MAX_IMAGE_EDGE)?;
        let mut bgra = vec![0u8; bytes];
        conv.CopyPixels(std::ptr::null(), stride, &mut bgra).ok()?;
        Some(Pixels { w, h, bgra })
    }
}

pub fn save_png_wic(path: &Path, px: &Pixels) -> bool {
    let Some(stride) = px.icon_stride() else {
        return false;
    };
    unsafe {
        let Ok(f) = wic() else { return false };
        let Ok(bmp) =
            f.CreateBitmapFromMemory(px.w, px.h, &GUID_WICPixelFormat32bppPBGRA, stride, &px.bgra)
        else {
            return false;
        };
        let Ok(conv) = f.CreateFormatConverter() else {
            return false;
        };
        if conv
            .Initialize(
                &bmp,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .is_err()
        {
            return false;
        }
        let Ok(stream) = f.CreateStream() else {
            return false;
        };
        if stream
            .InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)
            .is_err()
        {
            return false;
        }
        let Ok(enc) = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) else {
            return false;
        };
        if enc.Initialize(&stream, WICBitmapEncoderNoCache).is_err() {
            return false;
        }
        let mut fr = None;
        if enc.CreateNewFrame(&mut fr, std::ptr::null_mut()).is_err() {
            return false;
        }
        let Some(fr) = fr else { return false };
        if fr.Initialize(None).is_err() {
            return false;
        }
        if fr.SetSize(px.w, px.h).is_err() {
            return false;
        }
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        let _ = fr.SetPixelFormat(&mut fmt);
        if fr.WriteSource(&conv, std::ptr::null()).is_err() {
            return false;
        }
        if fr.Commit().is_err() {
            return false;
        }
        enc.Commit().is_ok()
    }
}

pub fn extract_app_icon(
    target: &AppTarget,
    custom_icon: Option<&str>,
    size_px: u32,
) -> Option<Pixels> {
    if let Some(icon_path) = custom_icon {
        if let Some(px) = load_image_wic(icon_path, size_px) {
            return Some(px);
        }
    }
    let parsing = match target {
        AppTarget::ShellApp { aumid } => format!("shell:AppsFolder\\{aumid}"),
        AppTarget::Executable { path, .. } => path.clone(),
        AppTarget::FolderPath { path } => path.clone(),
        AppTarget::Url { .. } => return None,
    };
    shell_item_icon(&parsing, size_px)
}

fn shell_item_icon(parsing_name: &str, size_px: u32) -> Option<Pixels> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(parsing_name), None).ok()?;
        let sz = size_px.clamp(32, 256) as i32;
        let hbmp: HBITMAP = factory
            .GetImage(
                SIZE { cx: sz, cy: sz },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let px = hbitmap_to_pbgra(hbmp, false);
        let _ = DeleteObject(hbmp.into());
        px
    }
}

fn hbitmap_to_pbgra(hbmp: HBITMAP, require_alpha: bool) -> Option<Pixels> {
    unsafe {
        let mut obj = windows::Win32::Graphics::Gdi::BITMAP::default();
        let ret = windows::Win32::Graphics::Gdi::GetObjectW(
            hbmp.into(),
            std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAP>() as i32,
            Some(&mut obj as *mut _ as *mut _),
        );
        if ret == 0 || obj.bmWidth <= 0 || obj.bmHeight <= 0 {
            return None;
        }
        let w = obj.bmWidth as u32;
        let h = obj.bmHeight as u32;
        let (_, bytes) = bgra_layout(w, h, MAX_ICON_EDGE)?;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; bytes];
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(buf.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        if lines != h as i32 {
            return None;
        }
        convert_icon_pixels(w, h, buf, require_alpha)
    }
}

fn convert_icon_pixels(w: u32, h: u32, bgra: Vec<u8>, require_alpha: bool) -> Option<Pixels> {
    let mut pixels = Pixels { w, h, bgra };
    pixels.icon_stride()?;
    let bgra = pixels.bgra.as_chunks_mut::<4>().0;
    if !bgra.iter().any(|p| p[3] != 0) {
        // All-zero alpha means a legacy bitmap. An HICON still needs its
        // separate AND mask, while a shell RGB thumbnail is opaque.
        if require_alpha {
            return None;
        }
        for p in bgra {
            p[3] = 255;
        }
    } else {
        for p in bgra {
            let alpha = u16::from(p[3]);
            for channel in &mut p[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    Some(pixels)
}

/// Extracts a live window's icon via `WM_GETICON` (`ICON_BIG` / `ICON_SMALL2` / `ICON_SMALL`)
/// falling back to `GetClassLongPtrW(GCLP_HICON / GCLP_HICONSM)`.
/// Safe against hung windows via `SendMessageTimeoutW(SMTO_ABORTIFHUNG, 120ms)`.
pub fn extract_hwnd_icon(target_hwnd: isize, size_px: u32) -> Option<Pixels> {
    if target_hwnd == 0 {
        return None;
    }
    unsafe {
        let h = hwnd(target_hwnd);
        let mut hicon_raw = 0usize;
        for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let mut out = 0usize;
            let ok = SendMessageTimeoutW(
                h,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                120,
                Some(&mut out),
            );
            if ok.0 != 0 && out != 0 {
                hicon_raw = out;
                break;
            }
        }
        if hicon_raw == 0 {
            hicon_raw = GetClassLongPtrW(h, GCLP_HICON);
        }
        if hicon_raw == 0 {
            hicon_raw = GetClassLongPtrW(h, GCLP_HICONSM);
        }
        if hicon_raw == 0 {
            return None;
        }
        // Returned HICON belongs to the target window/class — do NOT DestroyIcon!
        hicon_to_pbgra(HICON(hicon_raw as *mut _), size_px)
    }
}

fn hicon_to_pbgra(hicon: HICON, size_px: u32) -> Option<Pixels> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(hicon, &mut info).ok()?;

        // Check whether hbmColor already has native per-pixel alpha (modern Win10/11 32-bit icons).
        let mut color_dim = 0i32;
        let direct = if !info.hbmColor.is_invalid() {
            let mut obj = windows::Win32::Graphics::Gdi::BITMAP::default();
            let got = windows::Win32::Graphics::Gdi::GetObjectW(
                info.hbmColor.into(),
                std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAP>() as i32,
                Some(&mut obj as *mut _ as *mut _),
            );
            if got > 0 && obj.bmWidth > 0 && obj.bmHeight > 0 {
                color_dim = obj.bmWidth.max(obj.bmHeight);
                if obj.bmBitsPixel == 32 {
                    hbitmap_to_pbgra(info.hbmColor, true)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        if direct.is_some() {
            return direct;
        }

        // Legacy XOR+AND mask icon fallback: draw onto black & white 32-bit DIBs to recover exact alpha.
        let sz = if color_dim > 0 {
            color_dim.clamp(32, size_px.clamp(32, 160) as i32)
        } else {
            size_px.clamp(32, 64) as i32
        };
        let on_black = render_hicon_dib(hicon, sz, 0x00)?;
        let on_white = render_hicon_dib(hicon, sz, 0xff)?;
        let mut bgra = vec![0u8; on_black.len()];
        for ((dst, b), w) in bgra
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(on_black.as_chunks::<4>().0.iter())
            .zip(on_white.as_chunks::<4>().0.iter())
        {
            let diff_b = w[0].saturating_sub(b[0]);
            let diff_g = w[1].saturating_sub(b[1]);
            let diff_r = w[2].saturating_sub(b[2]);
            let alpha = 255u8.saturating_sub(diff_b.max(diff_g).max(diff_r));
            dst[0] = b[0].min(alpha);
            dst[1] = b[1].min(alpha);
            dst[2] = b[2].min(alpha);
            dst[3] = alpha;
        }
        Some(Pixels {
            w: sz as u32,
            h: sz as u32,
            bgra,
        })
    }
}

unsafe fn render_hicon_dib(hicon: HICON, sz: i32, bg_fill: u8) -> Option<Vec<u8>> {
    let edge = u32::try_from(sz).ok()?;
    let (_, byte_len) = bgra_layout(edge, edge, MAX_ICON_EDGE)?;
    let hdc_screen = GetDC(None);
    if hdc_screen.is_invalid() {
        return None;
    }
    let mem_dc = CreateCompatibleDC(Some(hdc_screen));
    ReleaseDC(None, hdc_screen);
    if mem_dc.is_invalid() {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: sz,
            biHeight: -sz,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let Ok(dib) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mem_dc);
        return None;
    };
    if bits.is_null() {
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem_dc);
        return None;
    }
    std::ptr::write_bytes(bits as *mut u8, bg_fill, byte_len);
    let old = SelectObject(mem_dc, dib.into());
    let drawn = DrawIconEx(mem_dc, 0, 0, hicon, sz, sz, 0, None, DI_NORMAL).is_ok();
    let mut out = vec![0u8; byte_len];
    if drawn {
        std::ptr::copy_nonoverlapping(bits as *const u8, out.as_mut_ptr(), byte_len);
    }
    let _ = SelectObject(mem_dc, old);
    let _ = DeleteObject(dib.into());
    let _ = DeleteDC(mem_dc);
    drawn.then_some(out)
}

#[derive(Default)]
pub struct ImportReport {
    pub items: Vec<AppItem>,
    pub duplicates: usize,
    pub invalid: usize,
}

impl ImportReport {
    pub fn summary(&self) -> Option<String> {
        let (added, duplicates, invalid) = (self.items.len(), self.duplicates, self.invalid);
        (added > 1 || duplicates > 0 || invalid > 0).then(|| {
            format!("Added {added}   •   Already present {duplicates}   •   Invalid {invalid}")
        })
    }
}

// COM may expand an 8.3 segment that is still present in the dropped path.
// Compare full names without resolving symlinks or rewriting saved launch data.
fn import_path(raw: &str) -> String {
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    let mut path = raw.replace('/', "\\");
    if path.contains('~') && !path.starts_with(r"\\") && Path::new(&path).is_absolute() {
        let source = HSTRING::from(&path);
        let size = unsafe { GetLongPathNameW(&source, None) };
        if (1..=32768).contains(&size) {
            let mut buf = vec![0; size as usize];
            let n = unsafe { GetLongPathNameW(&source, Some(&mut buf)) };
            if n > 0 && n < size {
                if let Ok(full) = String::from_utf16(&buf[..n as usize]) {
                    path = full;
                }
            }
        }
    }
    if path.len() > 3 {
        path.truncate(path.trim_end_matches('\\').len());
    }
    path
}

fn import_key(target: &AppTarget) -> String {
    match target {
        AppTarget::Executable {
            path,
            args,
            workdir,
        } => AppTarget::Executable {
            path: import_path(path),
            args: args.clone(),
            workdir: import_path(workdir),
        }
        .dedup_key(),
        AppTarget::FolderPath { path } => AppTarget::FolderPath {
            path: import_path(path),
        }
        .dedup_key(),
        _ => target.dedup_key(),
    }
}

fn known_imports(board: &deck_core::Board) -> std::collections::HashSet<String> {
    let mut keys = std::collections::HashSet::new();
    let mut add = |item: &AppItem| {
        keys.insert(import_key(&item.target));
    };
    board.dock.iter().for_each(&mut add);
    for slot in board.pages.iter().flat_map(|p| &p.slots) {
        match slot {
            deck_core::Slot::App(item) => add(item),
            deck_core::Slot::Folder(f) => f.items.iter().for_each(&mut add),
        }
    }
    keys
}

/// The board is borrowed read-only. The caller saves all accepted targets once.
pub fn import_paths(board: &deck_core::Board, paths: &[std::path::PathBuf]) -> ImportReport {
    let mut known = known_imports(board);
    let mut report = ImportReport::default();
    for path in paths {
        match resolve_dropped_path(path) {
            Some(item) if known.insert(import_key(&item.target)) => report.items.push(item),
            Some(_) => report.duplicates += 1,
            None => report.invalid += 1,
        }
    }
    report
}

fn internet_shortcut(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(65537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65536 {
        return None;
    }
    let text = if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if wide.len() % 2 != 0 {
            return None;
        }
        let units = wide
            .chunks_exact(2)
            .map(|u| u16::from_le_bytes([u[0], u[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&units).ok()?
    } else {
        String::from_utf8(bytes).ok()?
    };
    let mut in_section = false;
    let mut link = None;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case("[InternetShortcut]");
            continue;
        }
        if let Some((name, value)) = line.split_once('=') {
            if in_section
                && name.trim().eq_ignore_ascii_case("URL")
                && link.replace(value.trim()).is_some()
            {
                return None;
            }
        }
    }
    let link = link?;
    if link.len() > 8192
        || link
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '"' | '<' | '>'))
    {
        return None;
    }
    let (scheme, rest) = link.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if let Some(ip) = authority.strip_prefix('[') {
        let (ip, port) = ip.split_once(']')?;
        ip.parse::<std::net::Ipv6Addr>().ok()?;
        if !port.is_empty() {
            port.strip_prefix(':')?.parse::<u16>().ok()?;
        }
    } else {
        let host = if let Some((host, port)) = authority.split_once(':') {
            port.parse::<u16>().ok()?;
            host
        } else {
            authority
        };
        if host.trim_end_matches('.').split('.').any(|part| {
            part.is_empty()
                || !part
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        }) {
            return None;
        }
    }
    Some(link.to_owned())
}

pub fn resolve_dropped_path(path: &Path) -> Option<AppItem> {
    if path.to_str().is_none() || !path.exists() {
        return None;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("App")
        .to_string();
    if path.is_dir() {
        let p = path.to_string_lossy().to_string();
        return Some(AppItem {
            id: make_id("dir", &p),
            name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Folder")
                .to_string(),
            target: AppTarget::FolderPath { path: p },
            icon_path: None,
            accent_hex: None,
        });
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "lnk" => {
            let (target, args, workdir) = resolve_shortcut(path)?;
            let dest = Path::new(&target);
            if !dest.is_absolute() || !dest.exists() {
                return None;
            }
            let target = if dest.is_dir() && args.is_empty() {
                AppTarget::FolderPath { path: target }
            } else {
                if !dest.is_file() || (!workdir.is_empty() && !Path::new(&workdir).is_dir()) {
                    return None;
                }
                AppTarget::Executable {
                    path: target,
                    args,
                    workdir,
                }
            };
            Some(AppItem {
                id: make_id("lnk", &target.dedup_key()),
                name: stem,
                target,
                icon_path: None,
                accent_hex: None,
            })
        }
        "url" => {
            let url = internet_shortcut(path)?;
            Some(AppItem {
                id: make_id("url", &url),
                name: stem,
                target: AppTarget::Url { url },
                icon_path: None,
                accent_hex: None,
            })
        }
        _ => {
            let p = path.to_string_lossy().to_string();
            let workdir = path
                .parent()
                .map(|d| d.to_string_lossy().to_string())
                .unwrap_or_default();
            Some(AppItem {
                id: make_id("exe", &p),
                name: stem,
                target: AppTarget::Executable {
                    path: p,
                    args: String::new(),
                    workdir,
                },
                icon_path: None,
                accent_hex: None,
            })
        }
    }
}

fn resolve_shortcut(path: &Path) -> Option<(String, String, String)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        persist
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = vec![0u16; 32768];
        let decode = |b: &[u16]| {
            let n = b.iter().position(|&u| u == 0)?;
            if n >= b.len() - 1 {
                return None;
            }
            String::from_utf16(&b[..n]).ok()
        };
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let target = decode(&buf)?;
        buf.fill(0);
        link.GetArguments(&mut buf).ok()?;
        let args = decode(&buf)?;
        buf.fill(0);
        link.GetWorkingDirectory(&mut buf).ok()?;
        Some((target, args, decode(&buf)?))
    }
}

pub fn launch_app(owner: isize, target: &AppTarget, as_admin: bool) -> bool {
    let verb = if as_admin { w!("runas") } else { w!("open") };
    let (file, params, dir) = match target {
        AppTarget::ShellApp { aumid } => (
            format!("shell:AppsFolder\\{aumid}"),
            String::new(),
            String::new(),
        ),
        AppTarget::Executable {
            path,
            args,
            workdir,
        } => (path.clone(), args.clone(), workdir.clone()),
        AppTarget::Url { url } => (url.clone(), String::new(), String::new()),
        AppTarget::FolderPath { path } => (path.clone(), String::new(), String::new()),
    };
    unsafe {
        let file_h = HSTRING::from(&file);
        let params_h = HSTRING::from(&params);
        let dir_h = HSTRING::from(&dir);
        let params_p = if params.is_empty() {
            windows::core::PCWSTR::null()
        } else {
            windows::core::PCWSTR(params_h.as_ptr())
        };
        let dir_p = if dir.is_empty() {
            windows::core::PCWSTR::null()
        } else {
            windows::core::PCWSTR(dir_h.as_ptr())
        };
        let owner_hwnd = if owner != 0 { Some(hwnd(owner)) } else { None };
        let res = ShellExecuteW(owner_hwnd, verb, &file_h, params_p, dir_p, SW_SHOWNORMAL);
        res.0 as isize > 32
    }
}

/// Launches an `AppTarget` with no owner window (used by Taskbar new-instance / run-as-admin actions).
pub fn launch_target(target: &AppTarget, as_admin: bool) -> bool {
    launch_app(0, target, as_admin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_need_a_complete_bounded_buffer_before_native_reads_and_writes() {
        for (w, h) in [(0, 1), (1, 0), (1025, 1), (1, 1025), (u32::MAX, u32::MAX)] {
            assert_eq!(bgra_layout(w, h, MAX_ICON_EDGE), None);
        }
        assert_eq!(bgra_layout(u32::MAX, 1, u32::MAX), None);
        assert_eq!(bgra_layout(65536, 65536, u32::MAX), None);
        assert_eq!(
            bgra_layout(1024, 1024, MAX_ICON_EDGE),
            Some((4096, 4 * 1024 * 1024))
        );
        assert_eq!(
            bgra_layout(2560, 1440, MAX_IMAGE_EDGE),
            Some((10240, 14745600))
        );
        assert_eq!(bgra_layout(11, 3, MAX_ICON_EDGE), Some((44, 132)));
        for size in [0, 131, 132, 133] {
            let px = Pixels {
                w: 11,
                h: 3,
                bgra: vec![0; size],
            };
            assert_eq!(px.icon_stride(), (size == 132).then_some(44));
        }
    }

    #[test]
    fn bitmap_alpha_is_converted_once_and_legacy_window_masks_keep_their_fallback() {
        let legacy = vec![100, 155, 44, 0];
        assert!(convert_icon_pixels(1, 1, legacy.clone(), true).is_none());
        let opaque = convert_icon_pixels(1, 1, legacy, false).unwrap();
        assert_eq!(opaque.bgra, [100, 155, 44, 255]);
        for require_alpha in [false, true] {
            let raw = vec![100, 200, 255, 128, 100, 20, 10, 0];
            let alpha = convert_icon_pixels(2, 1, raw, require_alpha).unwrap();
            assert_eq!(alpha.bgra, [50, 100, 128, 128, 0, 0, 0, 0]);
            assert!(convert_icon_pixels(2, 1, vec![1, 2, 3, 4], require_alpha).is_none());
        }
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("deck-import-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn batch_keeps_first_spelling_and_counts_duplicates_across_dock_and_folders() {
        use deck_core::{Board, FolderItem, FolderSize, Slot};
        let tmp = Fixture::new("batch");
        let mut board = Board::default();
        let direct = tmp.write("direct.exe", []);
        let already = tmp.write("prior.exe", []);
        board.dock.push(resolve_dropped_path(&already).unwrap());
        board.pages[0].slots.push(Slot::Folder(FolderItem {
            id: "id".into(),
            name: "folder".into(),
            size: FolderSize::Medium,
            items: vec![resolve_dropped_path(&tmp.0).unwrap()],
        }));
        let web = tmp.write(
            "First.URL",
            "\u{feff}[InternetShortcut]\r\nURL=https://EXAMPLE.org/A\r\n",
        );
        let alias = tmp.write(
            "Second.url",
            "[InternetShortcut]\nurl=HTTPS://example.org/A",
        );
        let other = tmp.write("Other.url", "[InternetShortcut]\nURL=https://example.org/a");
        let bad = tmp.write("broken.lnk", b"not a shortcut");
        let original = board.clone();
        let report = import_paths(
            &board,
            &[
                web,
                alias,
                other,
                already,
                direct.clone(),
                direct,
                tmp.0.clone(),
                bad,
                tmp.0.join("missing"),
            ],
        );
        assert_eq!(
            (report.items.len(), report.duplicates, report.invalid),
            (3, 4, 2)
        );
        assert_eq!(report.items[0].name, "First");
        assert_eq!(report.items[1].name, "Other");
        assert_eq!(original, board);
    }

    #[test]
    fn internet_shortcuts_are_bounded_unambiguous_and_http_only() {
        let tmp = Fixture::new("urls");
        for url in [
            "",
            "file:///C:/x",
            "javascript:test",
            "https:///bad",
            "https://user@site",
            "http://host:bad",
            "https://a b",
            "https://bad\u{0}target",
            "https://a\nURL=https://b",
        ] {
            let path = tmp.write("bad.url", format!("[InternetShortcut]\nURL={url}"));
            assert!(resolve_dropped_path(&path).is_none(), "{url:?}");
        }
        let mut utf16 = vec![255, 254];
        utf16.extend(
            "[InternetShortcut]\r\nURL=https://example.org/测试"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        assert!(resolve_dropped_path(&tmp.write("wide.url", utf16)).is_some());
        let oversized = format!(
            "[InternetShortcut]\nURL=https://example.org/{}",
            "x".repeat(65536)
        );
        assert!(resolve_dropped_path(&tmp.write("large.url", oversized)).is_none());
        assert!(
            resolve_dropped_path(&tmp.write("wrong.url", "[other]\nURL=https://example.org/"))
                .is_none()
        );
    }

    #[test]
    fn real_shell_links_preserve_arguments_and_require_existing_targets() {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        let temp = Fixture::new("links");
        let target = temp.write("app.exe", []);
        let original = temp.0.join("one.lnk");
        let alternate = temp.0.join("two.lnk");
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
                link.SetWorkingDirectory(&HSTRING::from(temp.0.as_os_str()))
                    .unwrap();
                let file: IPersistFile = link.cast().unwrap();
                file.Save(&HSTRING::from(original.as_os_str()), true)
                    .unwrap();
                link.SetArguments(w!("--profile Other")).unwrap();
                file.Save(&HSTRING::from(alternate.as_os_str()), true)
                    .unwrap();
            }
            let report = import_paths(
                &deck_core::Board::default(),
                &[target.clone(), original.clone(), alternate],
            );
            assert_eq!(
                (report.items.len(), report.duplicates, report.invalid),
                (2, 1, 0),
                "unexpected fixture targets: {:?}",
                report.items.iter().map(|a| &a.target).collect::<Vec<_>>()
            );
            assert!(
                matches!(&report.items[1].target, AppTarget::Executable{args,..} if args=="--profile Other")
            );
            fs::remove_file(target).unwrap();
            assert!(resolve_dropped_path(&original).is_none());
            CoUninitialize();
        }
    }
}

#[cfg(test)]
mod import_summary_tests {
    use super::*;
    #[test]
    fn a_single_success_is_quiet_but_failures_and_duplicates_are_reported() {
        let mut report = ImportReport::default();
        assert_eq!(report.summary(), None);
        report.invalid = 1;
        assert_eq!(
            report.summary().unwrap(),
            "Added 0   •   Already present 0   •   Invalid 1"
        );
        report.duplicates = 3;
        assert!(report.summary().unwrap().contains("Already present 3"));
        report.items.push(AppItem {
            id: "a".into(),
            name: "x".into(),
            target: AppTarget::ShellApp { aumid: "x".into() },
            icon_path: None,
            accent_hex: None,
        });
        assert!(report.summary().unwrap().contains("Added 1"));
        report.invalid = 0;
        report.duplicates = 0;
        assert_eq!(report.summary(), None);
        report.items.push(report.items[0].clone());
        assert!(report.summary().unwrap().contains("Added 2"));
    }
}

#[cfg(test)]
mod target_identity {
    use super::*;
    #[test]
    fn directory_separators_do_not_disguise_equivalent_launch_settings() {
        let make = |dir: &str, args: &str| AppTarget::Executable {
            path: r"C:\Apps\App.exe".into(),
            args: args.into(),
            workdir: dir.into(),
        };
        let target = import_key(&make("C:/Apps", "-p"));
        assert_eq!(target, import_key(&make(r"C:\Apps\", "-p")));
        assert_ne!(target, import_key(&make(r"C:\Users", "-p")));
        assert_ne!(target, import_key(&make(r"C:\Apps", "-P")));
        assert_ne!(target, import_key(&make("", "-p")));
    }
}
