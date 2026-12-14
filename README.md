# clipo

A fast, tiny screenshot tool for Windows 11. All lowercase, always.

Status: **screenshots work end to end**. Screen recording comes next.

## What works today

- Tray icon, left click opens the panel, right click opens the menu.
- Panel: home view with quick actions and recent captures (real thumbnails),
  plus a settings page with language, theme, toggles, folder picker, filename
  presets and a hotkey recorder. Fully rounded, black and white, small hover and
  open animations.
- Global hotkey `F10` → frozen screen, drag to select an area.
- Right click inside the selector → capture the whole monitor.
- Click without dragging → capture the window under the pointer.
- `Esc` cancels.
- Every capture is copied to the clipboard (DIBV5 + PNG) and saved as PNG in
  `Pictures\clipo`, then listed in the panel history.
- `Ctrl+F10` captures full screen straight away.
- English and Turkish UI strings, embedded at build time.

## Build

```
cargo build --release
```

The release binary is about 450 KB, idles around 11 MB of RAM, and sits near
40 MB while the panel is open (it stays at 0% CPU once the open animation
settles).

## Run

Launch `target\release\clipo.exe`. It lives in the tray and has no main window.
The debug build keeps a console so `eprintln!` messages are visible.

## Defaults

| Thing | Value |
|---|---|
| Area hotkey | `F10` |
| Full screen hotkey | `Ctrl+F10` |
| Output folder | `%USERPROFILE%\Pictures\clipo` |
| File name | `clipo_YYYY-MM-DD_HH-MM-SS.png` |
| Settings | `%APPDATA%\clipo\settings.json` |
| History | `%APPDATA%\clipo\history.json` |

## Layout

```
src/
  main.rs        process entry, DPI + COM setup
  controller.rs  hidden window, message loop, command dispatch
  tray.rs        tray icon and menu
  hotkeys.rs     hotkey parsing and registration
  overlay/       frozen-screen area selector (GDI)
  panel/         tray flyout (Direct2D), render.rs is the drawing layer
  capture.rs     Windows Graphics Capture wrapper
  monitor.rs     monitor enumeration and rectangles
  clipboard.rs   CF_DIBV5 + PNG clipboard writer
  encode.rs      PNG encoding
  storage.rs     settings and history on disk
  i18n.rs        translations
  theme.rs       colour palette
  flow.rs        capture → copy/save/history
locales/         en.json, tr.json
scripts/         dev helpers that drive the running app
```

One process, one UI thread, one message loop. The overlay and panel are just
windows on that thread, which keeps state simple and avoids sync bugs.

## Dev helpers

```
powershell -File scripts\dev.ps1 -Action panel        # open panel, screenshot it
powershell -File scripts\dev.ps1 -Action fullscreen   # trigger full screen capture
powershell -File scripts\dev-overlay.ps1              # fake a drag, check the crop
```

They screenshot into `%LOCALAPPDATA%\Temp\opencode`.

## Third-party assets

All are embedded in the binary.

| Asset | Source | Licence |
| --- | --- | --- |
| Outfit typeface | google/fonts | SIL Open Font License 1.1 |
| Lucide icons | lucide.dev | ISC |
| Shutter sound (camera-shutter-1-shot) | Woven SFX, assets.sfx.woven.video | CC0 1.0 |
