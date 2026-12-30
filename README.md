# SmoothDeck

A **Windows 11** native Bento Desktop and floating Glass Taskbar replacement built in Rust directly on top of the MIT/Apache-2.0 rendering, animation, and color crates from [`fursonek/smooth`](https://github.com/fursonek/smooth) (`smooth-compose`, `smooth-motion`, `smooth-shapes`, pinned to rev `f8599a83c7216d11eca02cb884f4af203839281f`).

## 1.0.0-rc.1 · 供隔离验收

这是 Windows 11 x64 候选版。尚未完成正式签名、交互式桌面验收、升级回滚复测和 24 小时观测。请使用有快照的测试虚拟机与全新配置。**直接双击会启动桌面接管**。初次试用请用下面的 `--try` 命令。查看[变更记录](CHANGELOG.md)、[同类工具调研](docs/RESEARCH.md)和[路线图](ROADMAP.md)。

- 在桌面使用 Ctrl+Z 撤销布局编辑，Ctrl+Y 或 Ctrl+Shift+Z 重做。支持拼音首字母搜索、多文件拖入和键盘焦点。
- 按 F3 或在桌面中键单击查看页面缩略图。方向键预选，回车跳页，Esc 返回。
- [工作空间](docs/WORKSPACES.md)提供窗口位置预览、确认应用和还原。只操作已经打开且能唯一识别的窗口。
- [卡片和主题](docs/EXTENSIONS.md)从本机 JSON 加载，托盘菜单可管理。F6 打开卡片，F1 查看全文。高对比度与减少动画选项优先。

[验收包使用与制作](docs/VM_REVIEW.md) · [实测记录与离线总览](docs/ACCEPTANCE.md) · [签名与正式发布条件](docs/RELEASE.md) · [安装和回滚](docs/INSTALLATION.md)

## Trying the release candidate

This unsigned candidate needs a disposable Windows 11 VM with a snapshot.
Use a new profile. Starting the executable without flags can hide the native
desktop icons and taskbar. Review the [changes](CHANGELOG.md) and
[licensing notices](docs/THIRD_PARTY.md) before redistributing builds.

In PowerShell, from the directory containing the executable, run the following
commands one at a time. Keep the same terminal open so the profile stays selected.

```powershell
$env:SMOOTHDECK_HOME = Join-Path $env:TEMP ("smoothdeck-trial-" + [guid]::NewGuid())
.\smoothdeck.exe --diagnose | Out-String
Start-Process .\smoothdeck.exe -ArgumentList '--try'
# After checking the trial desktop
.\smoothdeck.exe --quit | Out-String
.\smoothdeck.exe --diagnose | Out-String
```

The first report should show `first_run`. Check that the native icons, taskbar
and work area remain unchanged. See the [Windows test guide](tests/windows/README.md)
before testing takeover or recovery.

## Features

### Native Windows 11 Desktop & Z-Order Layering
- **Persistent Bento Desktop**: SmoothDeck launches directly as your live Windows 11 Desktop surface, anchored immediately above Explorer's desktop host (`Progman` on default & Windows 11 24H2/26H2, or the owning `WorkerW` on 22H2/23H2 raised desktops) via `WM_WINDOWPOSCHANGING` — so every normal application window floats naturally above it.
- **`Win + D` (Show Desktop) Safe**: Automatically detects when Explorer raises the desktop host during `Win + D` and keeps SmoothDeck directly above it (and below the Glass Taskbar), to keep the grid reachable.
- **Keyboard Focus Without Covering Apps**: Clicking Search, inline folder rename, or drag-and-drop activates keyboard input while preserving Desktop Z-order beneath open application windows.
- **Desktop ↔ Overlay Hotkey Mode**: Press `Alt + Space` (or left-click the tray icon / middle-click or `Ctrl`-click the taskbar Home button) from inside any app to temporarily promote SmoothDeck above open windows as an instant Spotlight/Bento overlay; press `Esc`, hit the hotkey again, or launch an app to drop smoothly back to the Desktop layer without ever hiding your desktop.
- **Non-Destructive Native Icon Hiding**: Hides Explorer's desktop `SysListView32` (`FolderView`) via `ShowWindowAsync` without mutating Windows registry settings, preserving your native icon positions and wallpaper for live frosted glass.

### Floating Transparent-Glass Taskbar
- **Two-Window Click-Through Architecture**: Renders frosted glass islands (`Backdrop::Live` via `HostBackdropBrush` + saturation, luminous 1px rim, soft elevation shadow) on a full-monitor click-through DirectComposition window, paired with a tightly bounded, `SetWindowRgn`-shaped non-activating (`MA_NOACTIVATE`) hit window so empty space around the floating pills passes clicks through to the windows underneath.
- **Work-Area Reservation**: Registers an RAII Windows AppBar (`SHAppBarMessage`) so maximized windows stop cleanly above the floating taskbar, while SmoothDeck's Desktop Bento grid reserves matching bottom clearance and hides the redundant in-desktop dock automatically.
- **Main App Island (Center)**:
  - **SmoothDeck Home Button**: Left-click toggles Show Desktop / returns to Desktop; middle-click or `Ctrl`-click opens Overlay Spotlight Search; right-click opens taskbar menu.
  - **Unified Pinned + Running Apps**: Merges up to 16 pinned apps with live running Windows applications (`EnumWindows` + `DWMWA_CLOAKED` + UWP `ApplicationFrameWindow` unwrapping + `SetWinEventHook` + `SHELLHOOK`) using 3-tier deduplication (AUMID → normalized path → safe exe stem & shell aliases, isolating `ApplicationFrameHost.exe`).
  - **Smooth `Lens` Hover Magnification & Tactile Feedback**: Supersampled icons (`1.35×`) magnify upward smoothly on hover with `hop`/`dip`/`bloom` click feedback, running/active/multi-window/flashing indicators, drag-to-reorder pinned apps, hover tooltips (`220ms` dwell, instant slide between items), `+N` overflow popover, and rich right-click item & chrome context menus.
- **Right System & Control Island**: Quick buttons for **Edit Desktop**, **Background Studio**, **Settings**, tabular-numeral live **Clock & Date** (minute-aligned timer, 12h/24h system format), and far-right **Show Desktop** button with Fitts's Law corner hit area.
- **Fullscreen Game & Video Auto-Hide**: Detects exclusive Direct3D fullscreen (`SHQueryUserNotificationState`) and borderless fullscreen video/games, smoothly sliding the taskbar off-screen (`Carrier::leave`), clearing input hit regions, and pausing background GPU shaders until fullscreen or session lock ends.

### Explorer recovery

SmoothDeck records the taskbar auto-hide setting, each taskbar's visibility
and desktop icon visibility in `native_shell_state.json` before hiding anything
or reserving the bottom edge. The state file lives beside `board.json`.
Startup stops if the profile is unreadable, a previous recovery is still
pending, or the recovery watcher cannot confirm that it is ready.

One desktop can own Explorer in a Windows session. The watcher holds the
same session lock and waits for the main process to exit. After a crash it
tries to restore Explorer up to 30 times, leaving the app closed. Recovery
checks actual visibility and the auto-hide flag before clearing the relevant
part of the journal. An unavailable Explorer or a stopped watcher may still
require manual recovery.

If the tray is unavailable, press **Ctrl + Alt + Shift + Q** to quit and
restore Explorer in normal mode. This shortcut is independent of the overlay
shortcut. If another application has claimed it, SmoothDeck leaves that
binding intact and shows a warning. Use `smoothdeck.exe --quit` instead.

Run `smoothdeck.exe --restore` from a terminal using the same
`SMOOTHDECK_HOME` as the original instance. This asks that instance to
close first. A nonzero exit code means recovery could not be confirmed.
Wait for Explorer to return and retry. Preserve an unreadable journal and
the profile directory for diagnosis. Repeating recovery with no pending
journal leaves Explorer unchanged.

### CLI Flags

| Command | Behavior |
|---|---|
| `smoothdeck.exe` | Launch persistent Bento Desktop + Glass Taskbar (or toggle Overlay on existing instance) |
| `smoothdeck.exe --try` | **Safe Trial Mode**: does **not** hide native taskbar or desktop icons, skips AppBar reservation and watchdog, and floats the Glass Taskbar cleanly above Windows' native taskbar |
| `smoothdeck.exe --restore` | Quit this profile and retry pending Explorer recovery |
| `smoothdeck.exe --diagnose` | Inspect this profile and print a read-only JSON report |
| `smoothdeck.exe --recover-layout` | Restore a missing or damaged layout from the newest readable local backup with SmoothDeck closed |
| `smoothdeck.exe --theme-import FILE` / `--theme-export FILE` | Import a local JSON theme or export to a new file |
| `smoothdeck.exe --theme-restore` / `--theme-reset` | Swap with the previous theme or restore defaults |
| `smoothdeck.exe --cards-install FILE` / `--cards-export FILE` | Replace the pack or export without checkmarks |
| `smoothdeck.exe --cards-list` / `--cards-remove` | List counts or delete cards including local checkmarks |
| `smoothdeck.exe --workspace-inventory` / `--workspace-capture FILE` | Inspect eligible windows or capture positions to a new file |
| `smoothdeck.exe --workspace-plan FILE INVENTORY` / `--workspace-preview FILE` | Plan offline or preview against open windows |
| `smoothdeck.exe --workspace-apply FILE` | Apply a reviewed plan to matching open windows |
| `smoothdeck.exe --workspace-restore` / `--workspace-keep` | Undo the last move or discard the undo record |
| `smoothdeck.exe --quit` | Close this profile, wait for exit and report pending recovery |
| `smoothdeck.exe --version` | Print version information |
| `smoothdeck.exe --help` | Show CLI usage |

### Check a profile

Run `.\smoothdeck.exe --diagnose | Out-String` in PowerShell to inspect the
selected profile, including any `SMOOTHDECK_HOME` override. The command
creates no directories, sends no commands to running instances and makes no
repairs. Its JSON contains version numbers, status codes and counts. It omits
file paths, launch commands, application names and error text.

- Exit code `0` means a clean offline profile, a first run or a readable legacy
  profile that will migrate on startup. Exit code `1` calls for review, including
  when the profile is running. Exit code `2` means invalid arguments.
- Close a running instance and repeat the check before acting. The inspection
  reads files separately and can observe changes during a save.
- `layout.backups` lists the three slots newest first. For `recover_layout`,
  `layout.recover_from` is the one-based slot that recovery would read.
  `upgrade_required` means the layout needs a newer build. Check
  `layout.unsaved` before recovering. A null count means the directory could
  not be fully inspected. Even a valid primary can have damaged backups.
- `shell` reports the recovery journal. Use `--restore` for `pending_restore`.
  Preserve an invalid or unreadable journal for inspection. A clear journal
  alone cannot verify Explorer visibility.

### Layout recovery

SmoothDeck keeps the previous three layouts next to `%LOCALAPPDATA%\SmoothDeck\board.json`
(or in `SMOOTHDECK_HOME` when set). The newest snapshot is `board.json.1.bak`.
An explicit path to the default directory uses the default instance lock.
Relative paths are resolved at startup. Use the same absolute directory for
recovery commands from another working directory. Close all running instances
before changing versions or moving a profile.

Unchanged saves do not rotate backups. If an older layout overflows its
grid, startup moves the overflow to following pages in order and keeps the
original layout in the backup history. Legacy v1 folders keep their original
one-cell footprint unless an explicit card size was saved.

Close SmoothDeck before editing the layout or syncing a profile. Before a
save, the app checks the layout against the exact bytes it loaded or last
saved. If another program changed the file, the app reports a conflict.
A separate writer can still race the final file replacement.

When an edit fails to save, the first warning reports whether SmoothDeck
could keep a separate `board.json.unsaved.N` copy. On normal exit it retries,
then tries to keep any later changes in a new copy if the conflict persists.
A full or read-only disk can prevent this. A forced exit can lose later edits.
These copies stay outside the backup rotation. If the primary is missing
and only numbered unsaved copies remain, startup stops before creating a
new layout. Run `--diagnose` to check which files need attention. To use a
copy, close SmoothDeck, back up the entire profile and compare the copies.
Copy the desired file to `board.json` before restarting. Keep your backup
until the layout and its background files have been checked.

If a layout is missing or corrupt, close SmoothDeck, copy the profile folder
somewhere safe, then run `smoothdeck.exe --recover-layout` from a terminal.
Recovery preserves the damaged bytes in a new `board.json.damaged.N` file and
skips invalid snapshots. It refuses to overwrite a valid or newer layout. It
does not start the desktop or change Explorer. Use `--restore` for Explorer
visibility and taskbar recovery.

### Upgraded DirectWrite Text Rendering & Windows 11 Text Size (`100%–225%`)
- **Dedicated `TextEngine` / `TextSurface` (`crates/deck-win/src/text.rs`)**:
  - Native DPI rendering (`SetDpi(96.0 * scale)` + integer pixel-snapped DIP coordinates) with `IDWriteFactory3` custom rendering parameters (`grayscaleEnhancedContrast = 1.0`, `DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC`, `DWRITE_GRID_FIT_MODE_ENABLED`) and `IDWriteTextLayout2` optical alignment.
  - **3-Tier Windows 11 Optical Font Stack**: Uses `Segoe UI Variable Small` (`<= 13.5` DIP), `Segoe UI Variable Text`, and `Segoe UI Variable Display` with automatic `Segoe UI` fallback on Windows 10.
  - **Wallpaper-Proof Optical Halo**: GPU `CLSID_D2D1Shadow` dual-pass Gaussian halo (ambient + tight contact shadow) with adaptive `LabelTone` contrast for dark shaders, bright wallpapers, light/dark glass cards, and hover-illuminated tight label pills.
  - **Hover-Isolated Crisp Labels**: Hover (`1.07×`) and press (`0.91×`) animations scale only the icon container while keeping icon labels at 1:1 native physical pixels (zero bilinear text blur), with true 2-line wrapping and UTF-16 surrogate-safe ellipsis.
- **Live Windows 11 Text Size + `PerMonitorV2` Scaling**:
  - Reads `HKCU\Software\Microsoft\Accessibility\TextScaleFactor` (`100%–225%`) and listens to `WM_SETTINGCHANGE` to dynamically scale typography, tile label heights, folder card headers, top bar pills, scrollable drawers, context menus, Glass Taskbar clock/tooltips, and AppBar height as the system text size changes.
  - On small displays, SmoothDeck limits the effective scale to fit a 640 × 460 logical canvas inside the available pixels. The saved scale preference stays unchanged.
  - Layers cleanly on top of embedded `PerMonitorV2` DPI awareness ([`smoothdeck.manifest`](crates/deck-win/res/smoothdeck.manifest)), `WM_DPICHANGED`, and optional **UI Scale** (`85%`–`125%`) in Settings (with live `Windows Text Size: NNN%` readout).

### Same-Screen Multi-Folder Bento Grid
- **Higher Information Density**: Apps are organized into frosted glass **Bento folder cards** directly on Page 1 — launch apps inside folders with a single click without opening a modal first.
- **5 Resizable Folder Sizes** (`1×1 Compact`, `2×1 Strip`, `2×2 Card`, `3×2 Wide`, `4×2 Large`) with `+N more` overflow modal.
- **Cross-Folder Drag & Drop**: Drag apps across folders, extract to loose icons (folders auto-dissolve at 1 item), merge two icons into a `2×2` card, drag to the bottom zone or right-click **"Pin to Taskbar"** to copy-pin without removing from Bento folders, or drag to left/right screen edges to flip pages.

### Shortcuts and search

**Add & Organize** puts folder, grouping, file and new-page controls on
the first page. Use the footer arrows, the wheel inside the drawer or
Page Up / Page Down to browse all installed apps. Home returns to the tools,
End opens the last page and Esc closes the drawer. On a compact display
the first installed app may be on page two.

Search and pinning treat Windows paths with different casing or separators
as the same location. Two shortcuts to one executable stay distinct when
their arguments or working directories differ. HTTP and HTTPS links retain
case-sensitive paths, queries and fragments. The original launch parameters
stay unchanged in your layout.

Search keeps the highlighted launch target when the app list or pins change.
If that target disappears, the highlight clears. Press an arrow key to select
a result before pressing Enter, or click a result directly.

When multiple pins launch different profiles of the same executable, a
running window with no identifying app ID appears in its own taskbar group.
This keeps window actions separate from the profile shortcuts.

Left-click a taskbar menu command or a hidden app in the `+N` list by
pressing and releasing on the same row. Moving off the row or scrolling
cancels the press. A menu command is also canceled if the group gains or
loses windows or changes its launch target. Reopen the menu to review
the current group before choosing **Close All** again.

### Background Studio & Performance Architecture
- **Live Glass & Animated Scenes**: **Transparent Glass** (`FrostedGlass`), **Deep Desktop Blur** (`LiveDesktopBlur`), 4 built-in HLSL/3D scenes (`Aurora Silk`, `Liquid Nebula`, `Cyber Grid 3D`, `Crystal Warp 3D`) with `Eco` / `Balanced` / `High` quality presets, plus custom image, video (`MediaPlayerSurface`), `.obj` 3D model, and `.hlsl` shader uploads copied to `%LOCALAPPDATA%\SmoothDeck\backgrounds\`.
- **Off-Thread VSync GPU Renderer**: Shaders render on a dedicated `"smoothdeck-gpu"` thread paced by `DwmFlush()`. Animated backgrounds and video pause on battery power, in remote or disconnected sessions, while locked, and when covered by a fullscreen application. Playback resumes only when every pause condition clears.
- **Shared Compositor & Visual Caching**: Desktop `Scene` and `TaskbarUi` share a single `Rc<Gfx>` (`Compositor` + D2D/WARP device), per-visual `Hasher64` dirty caching, coalesced `WM_ICON_READY` / `WM_TRACKER_EVENT` wakes, and lazy `current_page ± 1` materialization.

### Background files and recovery

Background Studio imports the first supported file in a drop. It creates a private
copy under the profile's `backgrounds` directory, tries to initialize the scene,
then saves the selection. A copy, initialization or save error leaves the previous
selection in the layout and prompts SmoothDeck to reload it. A missing original
can still require a fallback.

If video decoding fails after the selection was saved, SmoothDeck stops the
player and tries to show Aurora Silk. The playback error appears in Background
Studio. The saved video selection stays in the profile so you can fix the codec
or choose a replacement. A future launch may retry that video.

Use UTF-8 for shader and OBJ sources. Imports and subsequent loads accept
up to 1 MiB of shader source or 32 MiB of OBJ text. Each OBJ may contain up to
1,048,576 positions, 1,048,576 normals and 1,048,576 face vertex references.
Each repeated reference counts separately. Simplify the model before importing
if it exceeds these limits. These text limits do not apply to images or video.

Removing a library entry keeps its file so earlier layout backups can still use
it. Include the `backgrounds` directory when backing up a profile. Keep the paths
in saved layouts in mind when moving a profile between computers.

## Controls & Shortcuts

| Input | Action |
|---|---|
| `Alt + Space` (default) / Tray Left-Click | Toggle SmoothDeck Overlay ↔ persistent Desktop |
| `Ctrl + Alt + Shift + Q` | Exit normal mode and restore Explorer |
| Folder arrows, mouse wheel, `Page Up` / `Page Down` or `←` / `→` | Navigate large folders without turning the desktop page |
| `Win + D` / Taskbar Home or Show Desktop | Show Desktop (reveals SmoothDeck Bento Desktop above `Progman`) |
| Middle-Click or `Ctrl` + Click Taskbar Home | Summon Overlay and focus Spotlight Search |
| Right-click a desktop item, folder header or empty area | Open the context menu. Use Up/Down, Home/End or page with PgUp/PgDn, the wheel or footer buttons. Enter selects, Esc dismisses. |
| Right-Click Taskbar Icon / Bar Chrome | Window actions (Focus, Minimize, New Instance, Pin/Unpin, Close) or SmoothDeck menu |
| Wheel or page buttons in the taskbar `+N` list and right-click menus | Browse all hidden apps or windows, including large groups |
| Middle-Click Taskbar App | Launch a new instance |
| Drag Pinned Taskbar Icon | Reorder pinned apps on the Glass Taskbar |
| Right-Click Tray Icon | Switch background, edit layout, rescan apps, startup, settings, **Restore Native Desktop & Taskbar**, quit |
| `Esc` | Dismiss menu / rename / search / drawer / folder / edit mode, or drop Overlay back to Desktop |
| Type on Desktop / Overlay | Search up to 24 ranked matches. The first match is selected initially. |
| Arrow keys, `Home` / `End`, `Enter` in search | Move the highlight, jump to the first or last match, or launch the highlighted app |
| Search arrows, mouse wheel or `Page Up` / `Page Down` | Change results pages while keeping the desktop page in place |
| `Left` / `Right` or Mouse Wheel | Slide between Desktop pages (scrolls drawer when hovering over it) |
| `F2` / Long-press / **Edit** | Toggle Jiggle Edit Mode |
| Drag to either edge | Preview the adjacent page. A new final page is created only on drop. Press `Esc` or right-click during the drag to cancel. |
| Drag App → Folder / App / Bottom Taskbar | Move across folders, merge into `2×2` card, or copy-pin to Taskbar |

## Building & Testing

### Pure-Rust core tests (Linux or Windows)
```bash
cargo test --locked -p deck-core
```

### Build Windows 11 executable natively on Windows (MSVC)
```powershell
cargo build --locked --release -p deck-win
# Output: target\release\smoothdeck.exe
```

### Cross-compile & clippy from Linux (`mingw-w64`)
```bash
rustup target add x86_64-pc-windows-gnu
sudo apt-get install -y mingw-w64
cargo clippy --locked --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo build --locked --release --target x86_64-pc-windows-gnu -p deck-win
# Output: target/x86_64-pc-windows-gnu/release/smoothdeck.exe
```

## License

MIT OR Apache-2.0. Depends on `smooth-compose`, `smooth-motion`, and `smooth-shapes` (MIT OR Apache-2.0) from `https://github.com/fursonek/smooth`.

## Development and maintenance

See the [roadmap](ROADMAP.md), [upstream comparison](docs/RESEARCH.md),
[engineering and Windows verification guide](docs/ENGINEERING.md) and
[maintenance runbook](docs/MAINTENANCE.md). Run `python scripts/verify.py`
from the checkout root for the same checks as CI. Use
`python scripts/queue_tasks.py report` to find the next available work and
`python scripts/queue_tasks.py review-plan` for the current review order.
Both commands accept `--json`.
