<h1 align="center">clipo</h1>

<p align="center">
  <a href="https://github.com/alper-dev/clipo/releases"><img src="https://img.shields.io/badge/version-0.1.0-black?style=flat-square" alt="Version 0.1.0"></a>
  <a href="https://github.com/alper-dev/clipo"><img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4?style=flat-square" alt="Windows 10 and 11"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="MIT licence"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat-square" alt="Built with Rust"></a>
</p>

A fast, tiny screenshot tool for Windows 10 and 11. Press **F10**, pick an area or a window, mark it up, and copy or save it in a moment. Native Win32, Direct2D and GDI, written in Rust: no Electron, no web view, no external runtime.

<p align="center">
  <img src="docs/screenshots/editor.jpg" alt="clipo quick editor" width="880">
  <br>
  <sub>Backdrop image is from <a href="https://pinterest.com/pin/1127940669218508601/">Pinterest</a>.</sub>
</p>

## Highlights

- **Instant capture.** The screen freezes and dims the same moment you press the hotkey. No waiting for a window to appear.
- **Small and quiet.** About 1.2 MB for the exe, around 12 MB of RAM idle, 0% CPU when nothing is moving.
- **Quick editor.** Pen, arrow, rectangle, text and blur (pixelate, smooth or frosted), with a movable and resizable crop.
- **Made for Windows.** Per-monitor DPI aware, works across multiple monitors, and follows your Windows light or dark theme.
- **Yours only.** Everything happens on your machine. No account, no cloud, no telemetry.
- **English and Turkish** UI, more languages can be added with a single JSON file.
- **Silent updates.** clipo checks GitHub Releases in the background and updates itself without admin rights.

> **Status:** v0.1.0 ships screenshots and the quick editor. Screen recording is planned for **v0.2.0** (the Record card and `F9` show a short notice for now).

## Features

### Screenshots

- `F10` starts the area selector: the screen freezes, dims, and cuts out the chosen area.
- Drag to select an area, click a window to capture it, or right click to capture the whole monitor.
- `Ctrl+F10` captures the full screen straight away. `Esc` cancels.
- A compact hint bar explains the controls, then hides once you start dragging. A live pill shows the selection size.
- Capture includes the mouse cursor by default (toggle in Settings).

### Quick editor

After choosing an area, the quick editor opens around it:

- Pen, arrow, rectangle, text and blur tools (`1`–`5`), with five colours: red, amber, green, blue and white.
- Blur styles: Pixelate, Blur (smooth) or Frosted, chosen in Settings → Capture.
- The rounded toolbar sits **outside** the selection: top, bottom, left or right, vertical on the sides. If no side fits, editing is skipped and the crop is saved as is.
- Move the crop with `Space` + drag, resize from the eight corner and edge handles. Drawings stay attached to the screen content they were drawn on.
- Right click removes the newest shape. `Enter` or the green tick saves, `Esc` cancels.
- Tool hover labels show the tool name and key. A first-use hint explains the controls and stays out of the way afterwards.

### Output and history

- Copy to clipboard (bitmap + PNG) and/or save to `Pictures\clipo`; both are toggleable.
- PNG or JPEG (quality slider, default 92%).
- File name presets: `clipo_{date}_{time}`, `clipo_{date}`, `{date}_{time}`. Local time is used.
- Recent list in the panel with real thumbnails: click a row to open it, hover for a reveal-in-Explorer button.
- Optional auto-delete of old clipo screenshots after 1–365 days. Only files clipo saved itself are touched.
- A translucent toast confirms every capture result (copied, saved, or nothing to do).

### Panel and settings

- Native Direct2D flyout from the tray icon, with a monochrome rounded look, hover/press fades, smooth scrolling and a slide transition between Home and Settings.
- Settings for language, theme (System/Dark/Light), history limit, Start with Windows, cursor, output folder, format, blur style, shutter sound + volume, notifications, and a hotkey recorder.
- Built-in first-run welcome guide, reopened from the `?` button.
- Tray left click opens the panel; right click opens the compact tray menu.

### Installer and auto-update

- A tiny custom installer and uninstaller (about 1.7 MB, no extra runtime), with the same clean look and animations as the app.
- Per-user install to `%LOCALAPPDATA%\Programs\clipo`; no admin prompt. Start Menu shortcut, Apps & Features entry, optional Start with Windows (on by default) and launch after install (on by default).
- The uninstaller can optionally remove your settings and history, and your saved screenshots. Unrelated files are never touched.
- Silent self-update from [GitHub Releases](https://github.com/alper-dev/clipo/releases): checks at startup and every 6 hours, swaps the exe in place and restarts. A manual **Check for updates** button and last-check time live in Settings → About.

## Screenshots

Every screenshot is the real app on Windows at 125% scaling.

<p align="center">
  <img src="docs/screenshots/panel.png" alt="clipo panel" width="270">
  &nbsp;&nbsp;
  <img src="docs/screenshots/settings.png" alt="clipo settings" width="270">
  &nbsp;&nbsp;
  <img src="docs/screenshots/installer.png" alt="clipo installer" width="330">
</p>

## Download and install

1. Open [Releases](https://github.com/alper-dev/clipo/releases).
2. Download `clipo-setup-0.1.0.exe`.
3. Run it. Defaults: Start with Windows **on**, launch after install **on**.
4. clipo starts in the system tray. Left click the tray icon to open the panel.

**Requirements:** Windows 10 version 1803 or later (tested on Windows 10 2004) and Windows 11. Windows 10 version 1803 is the theoretical minimum because of Windows Graphics Capture; older versions are not supported.

## Hotkeys and controls

| Action | Default | Where |
|---|---|---|
| Area screenshot | `F10` | Global |
| Full screen, straight away | `Ctrl+F10` | Global |
| Open panel | not set | Global, tray click also opens it |
| Record area | `F9` | Planned, shows a notice |
| Capture whole monitor | Right click | Area selector |
| Capture the window under the cursor | Click | Area selector |
| Cancel | `Esc` | Area selector |
| Switch tool (pen, arrow, rectangle, text, blur) | `1`–`5` | Quick editor |
| Save the crop | `Enter` or ✓ | Quick editor |
| Remove the newest shape | Right click | Quick editor |
| Move the crop | `Space` + drag | Quick editor |
| Resize the crop | Drag the 8 handles | Quick editor |

Global hotkeys can be changed in **Settings → Hotkeys**.

## Build from source

Prerequisites:

- Rust (edition 2024, stable)
- MSVC build tools and the Windows SDK (`rc.exe` is used to embed the app icon)
- PowerShell for the installer script

```powershell
# App (target\release\clipo.exe)
cargo build --release

# Tests
cargo test --release

# Installer (dist\clipo-setup-<version>.exe)
powershell -File scripts\build-installer.ps1
```

The release exe is about 1.2 MB. It idles around 12 MB of RAM and sits near 40 MB while the panel is open (0% CPU once animations settle). The debug build keeps a console so `eprintln!` output is visible.

Development helper scripts in `scripts\` launch the release build, drive the UI and save screenshots into `%LOCALAPPDATA%\Temp\opencode`. Generators for the embedded fonts, icons and app icon live there too; see the header comments in each script.

## How it is built

One process, one UI thread, one message loop. The overlay, panel, toast and installer are plain Win32 windows on that thread, which keeps state simple and avoids locks.

- **Capture:** Windows Graphics Capture + Direct3D 11, stitched into one desktop frame for multi-monitor crops.
- **Overlay and quick editor:** raw Win32 + GDI with an offscreen back buffer and anti-aliased strokes.
- **Panel:** Direct2D DC render target on a per-pixel alpha layered window; text through DirectWrite with the bundled Outfit font.
- **Toasts and sound:** own layered window; embedded CC0 shutter sound scaled in memory.
- **Installer:** one Rust binary that installs, and copies itself as the uninstaller.
- **Auto-update:** WinHTTP against the GitHub Releases API.

### Project layout

```
src/
  main.rs          entry point, DPI and COM setup
  controller.rs    hidden window, message loop, commands, hotkeys
  tray.rs          tray icon and menu
  flow.rs          capture -> clipboard / save / history / toast
  capture.rs       Windows Graphics Capture wrapper
  overlay/         area selector and quick editor (GDI)
  panel/           tray flyout and settings (Direct2D + DirectWrite)
  toast.rs         bottom-centre notification window
  sound.rs         shutter sound and volume scaling
  clipboard.rs     clipboard writer
  encode.rs        PNG (sRGB) and JPEG encoding
  storage.rs       settings, history, file names, retention helpers
  i18n.rs          translations
  fonts.rs         embedded Outfit setup
  icons.rs         Lucide icon subset (generated)
  theme.rs         colour palettes
  update.rs        background self-update
  autostart.rs, dialogs.rs, files.rs, retention.rs, monitor.rs, hotkeys.rs, state.rs, app.rs
installer/         custom setup and uninstaller crate
locales/           en.json, tr.json
assets/            fonts, sounds, icon sources
docs/              screenshots
scripts/           generators and dev helpers
```

### Data locations

| Thing | Location |
|---|---|
| Settings | `%APPDATA%\clipo\settings.json` |
| History | `%APPDATA%\clipo\history.json` |
| Screenshots | `%USERPROFILE%\Pictures\clipo` (changeable) |
| Default file name | `clipo_YYYY-MM-DD_HH-MM-SS.png` |
| Default image format | PNG (JPEG quality 92%) |
| Shutter sound volume | 25% |
| Auto-delete | off (30 days when enabled) |
| History limit | 200 |

## Versioning

clipo uses [Semantic Versioning](https://semver.org) with `v`-prefixed git tags such as `v0.1.0`.

- While below 1.0, new features bump the minor version (`0.1.0` → `0.2.0`) and bug fixes bump the patch version (`0.2.0` → `0.2.1`).
- `v0.1.0` is the first release: screenshots and the quick editor.
- `v0.2.0` is planned for screen recording.

See [CHANGELOG.md](CHANGELOG.md) for the full history. The version lives in `Cargo.toml`; the installer, updater and About page read it from there.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup, coding conventions, translation notes and how to build the installer.

## Licence

MIT. See [LICENSE](LICENSE). Use it, change it, share it, or build on it freely; just keep the copyright notice.

A credit ("clipo by Alper, https://github.com/alper-dev") is appreciated when you share something built with it, but it is not required.

### Third-party assets

All are embedded in the binary.

| Asset | Source | Licence |
|---|---|---|
| Outfit typeface | google/fonts | SIL Open Font License 1.1 |
| Lucide icons | lucide.dev | ISC |
| Shutter sound (camera-shutter-1-shot) | Woven SFX, assets.sfx.woven.video | CC0 1.0 |

`assets/icon.png` is clipo's own icon; `assets/icon.ico` and `installer\assets\*.ico` are generated from it or the installer artwork by the scripts in `scripts\`.
