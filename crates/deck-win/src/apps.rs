use crate::win_util::{hwnd, take_pwstr};
use deck_core::model::{make_id, AppItem, AppTarget};
use std::path::Path;
use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, SIZE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Link_Arguments, PKEY_Link_TargetParsingPath};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, IShellItemImageFactory,
    IShellLinkW, SHCreateItemFromParsingName, SHGetKnownFolderItem, ShellExecuteW, ShellLink,
    BHID_EnumItems, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Premultiplied BGRA pixels.
#[derive(Clone)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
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
        let mut best: Option<(u32, windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode)> = None;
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
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut bgra).ok()?;
        Some(Pixels { w, h, bgra })
    }
}

pub fn save_png_wic(path: &Path, px: &Pixels) -> bool {
    unsafe {
        let Ok(f) = wic() else { return false };
        let Ok(bmp) = f.CreateBitmapFromMemory(
            px.w,
            px.h,
            &GUID_WICPixelFormat32bppPBGRA,
            px.w * 4,
            &px.bgra,
        ) else {
            return false;
        };
        let Ok(conv) = f.CreateFormatConverter() else { return false };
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
        let Ok(stream) = f.CreateStream() else { return false };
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

pub fn extract_app_icon(target: &AppTarget, custom_icon: Option<&str>, size_px: u32) -> Option<Pixels> {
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
            .GetImage(SIZE { cx: sz, cy: sz }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
            .ok()?;
        let px = hbitmap_to_pbgra(hbmp);
        let _ = DeleteObject(hbmp.into());
        px
    }
}

fn hbitmap_to_pbgra(hbmp: HBITMAP) -> Option<Pixels> {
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
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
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
        if lines == 0 {
            return None;
        }
        // Check if alpha channel is all zero (legacy RGB bitmap); if so force opaque.
        let any_alpha = buf.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if !any_alpha {
            for p in buf.as_chunks_mut::<4>().0 {
                p[3] = 255;
            }
        } else {
            // Ensure premultiplied BGRA for Direct2D.
            for p in buf.as_chunks_mut::<4>().0 {
                let a = p[3] as u16;
                p[0] = ((p[0] as u16 * a + 127) / 255) as u8;
                p[1] = ((p[1] as u16 * a + 127) / 255) as u8;
                p[2] = ((p[2] as u16 * a + 127) / 255) as u8;
            }
        }
        Some(Pixels { w, h, bgra: buf })
    }
}

pub fn resolve_dropped_path(path: &Path) -> Option<AppItem> {
    if !path.exists() {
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
            if let Some((target, args, workdir)) = resolve_shortcut(path) {
                if !target.is_empty() {
                    let seed = format!("{target}|{args}");
                    return Some(AppItem {
                        id: make_id("lnk", &seed),
                        name: stem,
                        target: AppTarget::Executable { path: target, args, workdir },
                        icon_path: None,
                        accent_hex: None,
                    });
                }
            }
            let p = path.to_string_lossy().to_string();
            Some(AppItem {
                id: make_id("lnk", &p),
                name: stem,
                target: AppTarget::Executable {
                    path: p,
                    args: String::new(),
                    workdir: String::new(),
                },
                icon_path: None,
                accent_hex: None,
            })
        }
        "url" => {
            let text = std::fs::read_to_string(path).ok()?;
            for line in text.lines() {
                if let Some(rest) = line.trim().strip_prefix("URL=") {
                    let url = rest.trim().to_string();
                    if !url.is_empty() {
                        return Some(AppItem {
                            id: make_id("url", &url),
                            name: stem,
                            target: AppTarget::Url { url },
                            icon_path: None,
                            accent_hex: None,
                        });
                    }
                }
            }
            None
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
        persist.Load(&HSTRING::from(path.as_os_str()), STGM_READ).ok()?;
        let mut target_buf = [0u16; 1024];
        let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), 0);
        let mut args_buf = [0u16; 1024];
        let _ = link.GetArguments(&mut args_buf);
        let mut dir_buf = [0u16; 1024];
        let _ = link.GetWorkingDirectory(&mut dir_buf);

        let from_buf = |b: &[u16]| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            String::from_utf16_lossy(&b[..end])
        };
        let _unused: Option<(*mut ITEMIDLIST, IPropertyStore, PWSTR)> = None;
        Some((from_buf(&target_buf), from_buf(&args_buf), from_buf(&dir_buf)))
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
        AppTarget::Executable { path, args, workdir } => {
            (path.clone(), args.clone(), workdir.clone())
        }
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
        let res = ShellExecuteW(
            Some(hwnd(owner)),
            verb,
            &file_h,
            params_p,
            dir_p,
            SW_SHOWNORMAL,
        );
        res.0 as isize > 32
    }
}
