<h1 align="center">clipo</h1>

<p align="center">
  <a href="https://github.com/alper-dev/clipo/releases"><img src="https://img.shields.io/badge/version-0.4.0-black?style=flat" alt="Version 0.4.0"></a>
  <a href="https://github.com/alper-dev/clipo"><img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4?style=flat" alt="Windows 10 and 11"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green?style=flat" alt="MIT licence"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/built%20with-Rust-dea584?style=flat" alt="Built with Rust"></a>
</p>

<p align="center">
  <b>Fast, tiny screenshots and screen recording for Windows 10 and 11.</b><br>
  Native Rust. No Electron, no web view, no runtime. About 1.4&nbsp;MB.
</p>

<p align="center">
  <a href="https://github.com/alper-dev/clipo/releases/latest/download/clipo-setup-0.4.0.exe"><img src="https://img.shields.io/badge/Download%20for%20Windows-v0.4.0-111111?style=for-the-badge" alt="Download for Windows"></a>
</p>

<p align="center">
  <img src="docs/screenshots/editor.jpg" alt="clipo quick editor" width="860">
  <br>
  <sub>Backdrop image: <a href="https://pinterest.com/pin/1127940669218508601/">Pinterest pin 1127940669218508601</a> (screenshot backdrop only).</sub>
</p>

- **`F10` screenshots.** Freezes the screen. Drag an area, click a window, or right click for full screen.
- **`F9` screen recording.** Dims the monitor live and opens a bar to pick microphone and system audio devices (or turn them off), output resolution (native or lower standard heights such as 1080p, 720p, 480p) and frame rate (30 or 60 fps), then Start records that monitor to an H.264 + AAC MP4. Enter starts, Esc cancels, F9 stops.
- **Quick editor:** pen, arrow, rectangle, text and blur (pixelate, or Gaussian with adjustable blur strength). Rounded toolbar, movable crop, resize handles.
- **Output:** screenshots to clipboard and/or file (PNG or JPEG), recordings to `Videos\clipo` (H.264 + AAC MP4), recent captures with video thumbnails, saved image and video size totals, optional auto-delete of old captures.
- **Native and quiet:** Direct2D panel, ~12 MB idle, 0% CPU. English and Turkish.
- **Simple setup:** small per-user installer, no admin, silent GitHub updates.

<p align="center">
  <img src="docs/screenshots/panel.png" alt="clipo panel" width="215">
  &nbsp;&nbsp;
  <img src="docs/screenshots/settings.png" alt="clipo settings" width="215">
  &nbsp;&nbsp;
  <img src="docs/screenshots/installer.png" alt="clipo installer" width="270">
</p>

<p align="center"><b>Quick keys:</b> <code>F10</code> screenshot area · <code>Ctrl+F10</code> full screen · <code>F9</code> record screen · <code>Enter</code> start / save · <code>Esc</code> cancel · <code>1</code>–<code>5</code> editor tools · drag = select, click = window, right click = full screen · <code>Space</code> + drag moves crop. More keys and defaults below.</p>

<details>
<summary><b>Hotkeys and defaults</b></summary>

**Requirements:** Windows 10 version 1803 or later (tested on Windows 10 2004) and Windows 11.

| Action | Default | Where |
|---|---|---|
| Area screenshot | `F10` | Global |
| Full screen, straight away | `Ctrl+F10` | Global |
| Open panel | not set | Global; tray left click also opens it |
| Open recording bar / cancel or stop | `F9` | Global; pressing again cancels before Start or stops a recording |
| Start recording | `Enter` | Recording bar (or click Start) |
| Cancel / close recording popup | `Esc` | Recording bar |
| Capture whole monitor | Right click | Area selector |
| Capture window under cursor | Click | Area selector |
| Cancel screenshot | `Esc` | Area selector |
| Switch tool (pen, arrow, rectangle, text, blur) | `1`–`5` | Quick editor |
| Save the crop | `Enter` or ✓ | Quick editor |
| Remove newest shape | Right click | Quick editor |
| Move the crop | `Space` + drag | Quick editor |
| Resize the crop | Drag the 8 handles | Quick editor |

All global hotkeys can be changed in **Settings → Hotkeys**.

| Thing | Default |
|---|---|
| Screenshot folder | `%USERPROFILE%\Pictures\clipo` |
| Recordings folder | `%USERPROFILE%\Videos\clipo` |
| File name | `clipo_YYYY-MM-DD_HH-MM-SS.png` (recordings: `.mp4`) |
| Image format | PNG (JPEG quality 92%) |
| Recording output | Native resolution, 30 fps, H.264 + AAC MP4 |
| Recording audio | System audio on, microphone off |
| Blur style | Gaussian (also pixelate; blur strength 50%) |
| Shutter sound volume | 25% |
| Auto-delete | on (7 days) |
| History limit | 100 |
| Settings | `%APPDATA%\clipo\settings.json` |
| History | `%APPDATA%\clipo\history.json` |

Other settings: language (EN/TR), theme (System/Dark/Light), accent color and background color (presets or `#RRGGBB`), Start with Windows, mouse cursor capture, disabling Print Screen / Windows Snipping Tool while clipo runs, copy to clipboard, save to file, read-only screenshots folder, filename presets, notifications, reset with confirmation, update check and last-check status. The Home header links to the screenshots and recordings folders; Settings also has Open buttons for both folders. Recording devices, resolution and frame rate are picked in the `F9` bar and remembered.

</details>

<details>
<summary><b>Download, build and installer</b></summary>

Download `clipo-setup-0.4.0.exe` from [Releases](https://github.com/alper-dev/clipo/releases). It installs per user to `%LOCALAPPDATA%\Programs\clipo`, creates a Start Menu shortcut and an Apps & Features entry. Start with Windows and launch-after-install are on by default. No admin prompt.

Build from source (Rust edition 2024, MSVC build tools, Windows SDK with `rc.exe`, PowerShell):

```powershell
cargo build --release                              # target\release\clipo.exe
cargo test --release
powershell -File scripts\build-installer.ps1       # dist\clipo-setup-<version>.exe
```

The installer copies itself as `uninstall.exe`. It removes the app, shortcut, autostart entry and registry entry. Two optional checkboxes (off by default) also delete settings/history and screenshots/recordings saved by clipo. Unrelated files are never touched.

Dev helper scripts in `scripts\` launch the release build and capture UI screenshots into `%TEMP%\clipo-dev`: `dev.ps1 -Action panel|settings|fullscreen|capture`, `dev-overlay.ps1`. Generators for fonts (Outfit), icons (Lucide subset), app icon and installer icons are there too; see their header comments.

</details>

<details>
<summary><b>Technical notes</b></summary>

One process, one UI thread, one message loop for the app. Overlay, panel, recording bar/veil and toast are plain Win32 windows on that thread; the installer is a separate small Win32 exe.

- **Screenshot capture:** Windows Graphics Capture + Direct3D 11, stitched into one desktop frame for multi-monitor crops.
- **Screen recording:** full monitor under the cursor to H.264 + AAC MP4. A live dim veil and top bar on `F9` pick microphone and system audio devices, output resolution and 30/60 fps; both are excluded from the capture. Frames stay on the GPU (optional shader downscale) and go straight to a Media Foundation hardware H.264 encoder, with hardware CPU-frame and software fallbacks. WASAPI microphone and system loopback are event-driven, mixed into one 48 kHz stereo AAC track.
- **Overlay and quick editor:** Win32 + GDI on an offscreen back buffer, anti-aliased per-pixel strokes.
- **Panel and recording bar:** Direct2D DC render target on a per-pixel alpha layered window; DirectWrite text with bundled Outfit.
- **Toasts and sound:** own layered window; embedded CC0 shutter sound, volume scaled in memory.
- **Installer:** one Rust binary that installs and copies itself as the uninstaller.
- **Auto-update:** WinHTTP against the GitHub Releases API (startup + every 6 hours); installed copies also refresh the uninstaller and Apps & Features version.

```
src/
  main.rs, controller.rs, app.rs      entry, message loop, commands, hotkeys
  tray.rs, hotkeys.rs, autostart.rs   tray icon/menu and Run registry key
  capture.rs, monitor.rs              WGC capture, multi-monitor and DPI
  record.rs, audio.rs                 screen recording, F9 bar/veil, WASAPI audio
  overlay/                            area selector and quick editor (GDI)
  panel/                              tray flyout and settings (Direct2D)
  toast.rs, sound.rs                  notifications and shutter sound
  flow.rs, clipboard.rs, encode.rs    screenshot -> copy / save / history / toast
  storage.rs, retention.rs            settings, history, auto-delete
  i18n.rs, theme.rs, fonts.rs, icons.rs, state.rs
  dialogs.rs, files.rs, update.rs     folder picker, open/reveal, self-update
installer/                            custom installer and uninstaller crate
locales/                              en.json, tr.json
assets/                               fonts, sounds, shaders, icon sources
docs/screenshots/                     README images
scripts/                              generators and dev helpers
```

Versioning: [SemVer](https://semver.org) with `v` tags (`v0.4.0`). Under 1.0, features bump minor (`0.4.0`) and fixes bump patch (`0.4.1`). `Cargo.toml` is the version source for the app, installer, updater and About page. See [CHANGELOG.md](CHANGELOG.md).

</details>

<details>
<summary><b>Licence and credits</b></summary>

MIT. See [LICENSE](LICENSE). Use, change, share or build on it freely; keep the copyright notice. A credit ("clipo by Alper, https://github.com/alper-dev") is appreciated but not required.

Embedded third-party assets:

| Asset | Source | Licence |
|---|---|---|
| Outfit typeface | google/fonts | SIL Open Font License 1.1 |
| Lucide icons | lucide.dev | ISC |
| Shutter sound (camera-shutter-1-shot) | Woven SFX, assets.sfx.woven.video | CC0 1.0 |

`assets/icon.png` is clipo's own icon; the `.ico` files are generated from it or the installer artwork by scripts in `scripts\`.

</details>

<p align="center">
  <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a> · <a href="CHANGELOG.md">Changelog</a> · <a href="LICENSE">MIT Licence</a>
</p>
