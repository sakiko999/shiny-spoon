# SmoothDeck

A **Windows 11** fullscreen app entry manager built in Rust directly on top of the MIT/Apache-2.0 rendering, animation, and color crates from [`fursonek/smooth`](https://github.com/fursonek/smooth) (`smooth-compose`, `smooth-motion`, `smooth-shapes`, pinned to rev `f8599a83c7216d11eca02cb884f4af203839281f`).

## Features

### Same-Screen Multi-Folder Bento Grid
- **Higher Information Density**: Apps are automatically organized into frosted glass **Bento folder cards** directly on Page 1 — launch apps inside folders with a single click without opening a modal first.
- **5 Resizable Folder Sizes** (cycle via the resize pill in Edit Mode or pick directly from the right-click menu):
  - `1×1 Compact` — classic icon folder
  - `2×1 Strip` — horizontal 3-app strip
  - `2×2 Card` — default 6-app card (3×2)
  - `3×2 Wide` — 8-app card (4×2)
  - `4×2 Large` — 12-app card (6×2)
  - Overflow apps show a compact `+N more` 2×2 cluster tile that opens the morphing full folder modal.
- **Cross-Folder Drag & Drop**:
  - Drag apps straight from one folder card into another, onto empty grid space to extract as a loose app (folders auto-dissolve at 1 remaining item), onto another loose app to merge into a new `2×2` card, or into the bottom Dock (up to 8 pinned apps).
  - Drag near left/right screen edges to flip pages (or append a new page on the right).
- **One-Click Smart Group & New Folder**: Available in **Add & Organize** drawer and right-click context menu.
- **Safe Background Clicks**: Clicking empty space never accidentally closes SmoothDeck — it only dismisses open popups/drawers. Close cleanly via the top-right `×` button, `Esc`, global hotkey (`Alt + Space`), or tray icon.

### Windows 11 Screen Scaling (PerMonitorV2)
- Embedded `PerMonitorV2` DPI-awareness manifest ([`smoothdeck.manifest`](crates/deck-win/res/smoothdeck.manifest)) + `WM_DPICHANGED` handling + `GetDpiForWindow`.
- Pixel-snapped layout coordinates and responsive spacing for 100% / 125% / 150% / 175% / 200% monitors.
- Optional **UI Scale** multiplier (`85%`, `100%`, `115%`, `125%`) on top of Windows DPI in Settings.
- Icons extracted and cached at `160px` for crisp HiDPI rendering.

### Background Studio (Mini Wallpaper Engine)
- **Transparent Glass** (`FrostedGlass`): Luminous airy frosted glass over the live Windows 11 blurred desktop (`HostBackdropBrush` + saturation + diagonal sheen gradient).
- **Deep Desktop Blur** (`LiveDesktopBlur`): Richer Windows 11 Acrylic veil.
- **4 Built-in Animated HLSL / 3D Scenes** (`Aurora Silk`, `Liquid Nebula`, `Cyber Grid 3D`, `Crystal Warp 3D`) — stationary across page flips with subtle mouse parallax and **Render Quality** selector (`Eco` / `Balanced` / `High`).
- **Custom Uploads** (copied into `%LOCALAPPDATA%\SmoothDeck\backgrounds\`):
  - Images (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`, `.gif`)
  - Videos (`.mp4`, `.webm`, `.mov`, `.m4v`, `.wmv`, `.mkv` via looping WinRT `MediaPlayerSurface`, paused when hidden)
  - 3D Models (`.obj` via pure-Rust parser + three-point Blinn-Phong lighting)
  - Custom HLSL Pixel Shaders (`.hlsl`, `.ps`)

### Performance Architecture
- **Off-Thread VSync-Paced D3D11 Renderer**: Shaders/3D scenes render on a dedicated `"smoothdeck-gpu"` thread paced by `DwmFlush()` (sleeping on a `Condvar` at 0% CPU/GPU while hidden), using `DXGI_SWAP_EFFECT_FLIP_DISCARD` and adaptive render resolution scaled by DWM.
- **Shader Optimizations**: Analytic bounding-sphere early exit in `Crystal Warp 3D` and 4-octave FBM in `Liquid Nebula`.
- **Single-Pass Translucent Chrome**: Top bar pills, dots, dock, and folder cards use cheap single-pass glass tints (0 redundant `HostBackdropBrush` passes); only hidden-by-default modals (`folder`, `drawer`, `menu`) enable in-window backdrop blur.
- **Per-Visual Dirty Caching**: `TrackedGlass` + 64-bit `paint_sig` hashing ensures unchanged layers, chrome pills, and tiles are never re-rasterized.
- **Coalesced Async Icon Store**: Bursts of loaded icons coalesce into a single `WM_ICON_READY` message, with monotonic per-icon versions so only updated tiles repaint.
- **Lock-Free Mouse Parallax**: Mouse moves update shader parallax atomically without triggering D2D repaints.
- **Lazy Adjacent Pages**: Only `current_page ± 1` stay materialized in the compositor tree.

## Controls & Shortcuts

| Input | Action |
|---|---|
| `Alt + Space` (default) | Toggle SmoothDeck overlay |
| Left-click Tray Icon | Toggle SmoothDeck overlay |
| Right-click Tray Icon | Quick menu (backgrounds incl. Transparent Glass, edit, rescan, startup, settings, quit) |
| Top-right `×` / `Esc` | Close SmoothDeck (after dismissing menu/search/drawer/folder/edit mode) |
| Type anywhere | Instant Spotlight fuzzy search (`Enter` launches top result) |
| `Left` / `Right` or Mouse Wheel | Slide between pages (scrolls right drawer when hovering over it) |
| `F2` / Long-press / **Edit** | Toggle Jiggle Edit Mode |
| Click app inside folder card | Launch app immediately |
| Drag App → Folder card / App / Dock | Move across folders, merge into new `2×2` card, or pin to Dock |
| Right-click Folder Card | Open full view, rename, resize (`1×1`–`4×2`), remove |

## Building & Testing

### Pure-Rust core tests (Linux or Windows)
```bash
cargo test -p deck-core
```

### Build Windows 11 executable natively on Windows (MSVC)
```powershell
cargo build --release -p deck-win
# Output: target\release\smoothdeck.exe
```

### Cross-compile from Linux (`mingw-w64`)
```bash
rustup target add x86_64-pc-windows-gnu
sudo apt-get install -y mingw-w64
cargo build --release --target x86_64-pc-windows-gnu -p deck-win
# Output: target/x86_64-pc-windows-gnu/release/smoothdeck.exe
```

## License

MIT OR Apache-2.0. Depends on `smooth-compose`, `smooth-motion`, and `smooth-shapes` (MIT OR Apache-2.0) from `https://github.com/fursonek/smooth`.
