# SmoothDeck

A **Windows 11** fullscreen iPhone-style app entry manager built in Rust directly on top of the MIT/Apache-2.0 rendering, animation, and color crates from [`fursonek/smooth`](https://github.com/fursonek/smooth) (`smooth-compose`, `smooth-motion`, `smooth-shapes`, pinned to rev `f8599a83c7216d11eca02cb884f4af203839281f`).

## Features

### Core Launcher (SpringBoard-style)
- **Global Hotkey & System Tray**: Press `Alt + Space` (customizable in Settings) or left-click the tray icon to summon SmoothDeck fullscreen on the monitor under your cursor. Right-click the tray icon for quick background switching, layout editing, rescanning apps, startup toggle, and Settings.
- **Fluid Windows Compositor Animations**: Driven by `Windows.UI.Composition` springs via `smooth-compose` and exact interruptible spring physics from `smooth-motion` — zero stutter even when busy, zero idle CPU usage when hidden.
- **Freeform Grid Editing**:
  - Long-press (~450ms), press `F2`, or click **Edit** to enter **Jiggle Edit Mode** with staggered organic wobbling and red delete badges (`−`).
  - Drag and drop icons to reorder with silky spring neighbor reflow.
  - Drag near the left/right screen edges to flip pages (or automatically create a new page on the right).
  - **Folders**: Drag one app onto the center of another to create a frosted glass folder; drag apps in/out of folders (folders automatically dissolve back to a single app when one item remains). Click a folder to morph it open; click its title to rename inline.
  - **Bottom Dock**: Pin up to 8 favorite apps across all pages.
- **Instant Spotlight Search**: Start typing anywhere while SmoothDeck is open to fuzzy-search across dock, pages, folders, and all installed Windows apps; press `Enter` to launch the top hit.
- **External Drag-and-Drop**: Drop `.exe`, `.lnk`, `.url`, or folder items directly onto SmoothDeck to add them.
- **Persistent Atomic Storage**: Saved atomically to `%LOCALAPPDATA%\SmoothDeck\board.json` (override with `SMOOTHDECK_HOME`).

### Background Studio (Mini Wallpaper Engine)
Open via the palette icon in the top-right bar or from the tray menu:
- **Live Desktop Blur**: Windows 11 Acrylic `HostBackdropBrush` blur + saturation.
- **4 Built-in Animated HLSL / 3D Scenes** (rendered on Direct3D 11 + `DXGISwapChain1` composition surface, with subtle mouse & page parallax):
  - **Aurora Silk** — flowing northern lights ribbons and twinkling stars
  - **Liquid Nebula** — domain-warped iridescent silk plasma
  - **Cyber Grid 3D** — infinite perspective synthwave neon grid and retro sun
  - **Crystal Warp 3D** — raymarched glass octahedron with orbiting light rings
- **Custom Uploads** (copied into `%LOCALAPPDATA%\SmoothDeck\backgrounds\`, or drag-and-drop directly while Background Studio is open):
  - **Images**: `.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`, `.gif` (with automatic dominant accent color extraction via `smooth_shapes::color::accent`)
  - **Videos**: `.mp4`, `.webm`, `.mov`, `.m4v`, `.wmv`, `.mkv` (looping hardware-decoded WinRT `MediaPlayerSurface`, paused when hidden)
  - **3D Models**: `.obj` (pure-Rust Wavefront parser with fan triangulation, automatic normals, bounding-sphere normalization, three-point studio Blinn-Phong lighting, and mouse-controlled orbital rotation)
  - **Custom HLSL Pixel Shaders**: `.hlsl`, `.ps` (dynamically compiled via `d3dcompiler_47.dll`; receives `cbuffer FrameCB : register(b0) { float iTime; float iPage; float2 iResolution; float2 iMouse; float2 iPad; };`)
- **Dim Scrim Slider & Parallax Toggle**: Keep icon labels readable over bright backgrounds.

## Workspace Layout

```text
Cargo.toml
.github/workflows/build.yml   # Native windows-latest MSVC build + test workflow
crates/
  deck-core/                  # Pure Rust (tested on Linux & Windows)
    src/model.rs              # Board, Page, Slot, AppItem, FolderItem, Settings, Backgrounds
    src/layout.rs             # ScreenLayout math & drag intent resolver
    src/edit.rs               # Reorder, folder merge/extract/dissolve, dock, initial population
    src/search.rs             # Fuzzy search scorer & deduplication
    src/obj.rs                # Pure-Rust Wavefront .obj parser & normalizer
    src/store.rs              # Atomic JSON persistence & hotkey formatting
    tests/core_tests.rs       # Unit tests
  deck-win/                   # Windows 11 app (`smoothdeck.exe`)
    src/main.rs               # WinRT init, DispatcherQueue, DPI awareness, single-instance guard
    src/app.rs                # Controller & GetMessageW event loop
    src/scene.rs              # smooth-compose visual tree, glass panels, jiggle, drag/FX
    src/background.rs         # D3D11 SwapChain / MediaPlayer / WIC / LiveBlur engine
    src/shaders.rs            # Embedded HLSL shaders
    src/window.rs             # Win32 host/overlay windows & non-reentrant event queue
    src/apps.rs               # shell:AppsFolder discovery, icon extraction, shortcuts, launch
    src/icons.rs              # Async disk-cached icon store
    src/tray.rs               # System tray icon & native popup menu
    src/hotkey.rs             # Global hotkey registration
    src/win_util.rs           # Monitor DPI, registry theme/startup, file dialogs
```

## Controls & Shortcuts

| Input | Action |
|---|---|
| `Alt + Space` (default) | Toggle SmoothDeck overlay |
| Left-click Tray Icon | Toggle SmoothDeck overlay |
| Right-click Tray Icon | Quick menu (backgrounds, edit, rescan, startup, settings, quit) |
| Type anywhere | Instant Spotlight search (`Enter` launches top result) |
| `Left` / `Right` or Mouse Wheel | Slide between pages |
| `F2` / Long-press / **Edit** | Toggle Jiggle Edit Mode |
| Drag App → App center | Create new folder |
| Drag App → Folder | Add into folder |
| Drag App outside open Folder | Extract back to page (auto-dissolves at 1 remaining item) |
| Drag App → Dock | Pin/reorder dock (max 8 items) |
| Right-click Icon / Space | Context menu |
| `Esc` | Step back (menu → search → drawer → folder → edit mode → close) |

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
