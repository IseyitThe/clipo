# clipo

A fast, tiny screenshot tool for Windows 10 (1803 and later, tested on 2004) and Windows 11. All lowercase, always.

Status: **screenshots and the quick editor work end to end**. Screen recording
comes next.

## What works today

- **Tray icon.** Left click opens the panel; right click opens a menu (take
  screenshot, full screen, open clipo, settings, quit). The executable and tray
  use the same app icon (`assets/icon.ico`).
- **Panel** (native Direct2D, no web view):
  - Home: take screenshot, full screen and record cards, and the recent
    captures list with real thumbnails. Click a row to open it, hover for a
    reveal-in-Explorer button. Scrolls with the wheel.
  - Settings, grouped into cards: language (EN/TR), theme (System/Dark/Light),
    history limit, start with Windows; include cursor; output (copy to
    clipboard, save to file, folder picker, file name presets, PNG or JPEG with
    quality slider, auto-delete old screenshots after 1-365 days); feedback
    (shutter sound with volume slider, notifications); hotkey recorder; about.
  - Rounded, monochrome look with small hover, switch, scroll and page-slide
    animations. Text is Outfit, icons are Lucide.
- **Area capture (`F10`).** Frozen dimmed screen with a clear crop area.
  - Drag to select an area; release to open the quick editor.
  - Click a window to capture it. Right click captures the whole monitor.
  - `Ctrl+F10` captures full screen straight away. `Esc` cancels.
  - Top hint bar with icons; hides once a drag starts. A size pill shows the
    current width x height.
- **Quick editor** after selecting an area:
  - Tools: pen, arrow, rectangle, text, blur. Keys `1`-`5` switch. The blur
    style (Pixelate, Blur or Frosted) is picked in Settings → Capture.
    Colour palette of red (default), amber, green, blue, white.
  - Text: click to place, type, `Enter` or click the toolbar to commit;
    `Backspace` edits; `Esc` throws the box away.
  - Right click removes the newest shape. `Enter` or the toolbar tick accepts
    and saves; `Esc` cancels.
  - The toolbar is fully rounded and sits outside the crop, trying top, bottom,
    left then right (vertical column on the sides). If no side fits, editing is
    skipped and the crop is saved as is.
  - Resize from the 8 corner and edge-midpoint handles; hold `Space` and drag
    inside to move the crop. Shapes stay pinned to the screen content they were
    drawn on and are never lost. Moving and resizing are instant.
  - Multi-monitor and per-monitor DPI aware; a crop can span monitors.
- **Output.** Every capture is copied to the clipboard (DIBV5 + PNG) and/or
  saved to `Pictures\clipo` as PNG or JPEG (both toggleable), then listed in
  the panel history. File names use local time and the chosen preset.
- **Feedback.** Shutter sound (embedded CC0 recording) with adjustable volume
  (plays after capture even at 0% is silent), and a custom translucent toast at
  the bottom centre (success / error / info) reporting the outcome.
- **Auto retention.** When enabled, screenshots clipo itself saved in the save
  folder that are older than the chosen number of days are deleted at startup
  and after each save. Unrelated files are never touched.
- English and Turkish UI strings, embedded at build time.

Not done yet: screen recording (the Record card and record hotkey are stubs),
the "Open panel" hotkey defaults to unset (tray click opens the panel).

## Build

```
cargo build --release
```

Needs Rust with the MSVC toolchain and the Windows SDK `rc.exe` (the icon is
embedded as a resource via `embed-resource`).

The release binary is about 1.2 MB, idles around 12 MB of RAM, and sits near
40 MB while the panel is open (it stays at 0% CPU once animations settle).

## Installer

`clipo` has its own tiny installer and uninstaller (about 1.6 MB, no extra runtime).

```
powershell -File scripts\build-installer.ps1
```

This builds the app and the installer, and writes `dist\clipo-setup-<version>.exe`.

- Installs the app per user to `%LOCALAPPDATA%\Programs\clipo`, no admin
  needed, so silent self-update keeps working.
- Creates a Start Menu shortcut and an entry in Windows Settings -> Apps.
- Checkboxes in the installer: Start with Windows (on by default) and Launch
  after installing (on by default).
- The installer copies itself as `uninstall.exe`; that uninstaller removes the
  app, shortcut, autostart entry and registry entry. It offers two checkboxes
  (both off by default) to also delete your settings and history, and your
  saved screenshots. Unrelated files are never touched.

## Run

Launch `target\release\clipo.exe`. It lives in the tray and has no main window.
The debug build keeps a console so `eprintln!` messages are visible.

## Defaults

| Thing | Value |
|---|---|
| Area hotkey | `F10` |
| Full screen hotkey | `Ctrl+F10` |
| Record area hotkey | `F9` (stub) |
| Output folder | `%USERPROFILE%\Pictures\clipo` |
| File name | `clipo_YYYY-MM-DD_HH-MM-SS.png` |
| Image format | PNG (JPEG quality default 92%) |
| Shutter sound volume | 25% |
| Auto-delete | off (30 days when enabled) |
| History limit | 200 |
| Settings | `%APPDATA%\clipo\settings.json` |
| History | `%APPDATA%\clipo\history.json` |

## Layout

```
src/
  main.rs          process entry, DPI + COM setup, embedded icon font
  app.rs           command ids between controller and windows
  controller.rs    hidden window, message loop, command dispatch, hotkeys
  tray.rs          tray icon and menu
  hotkeys.rs       hotkey parsing and registration
  monitor.rs       monitor enumeration, work areas, DPI
  capture.rs       Windows Graphics Capture wrapper and desktop stitching
  overlay/         frozen-screen selector (GDI) and quick editor
    mod.rs         overlay window(s), input, paint
    editor.rs      tools, shapes, crop move/resize, toolbar layout
    gdi.rs         small GDI surface (blits, AA strokes, text, icons)
  panel/           tray flyout (Direct2D)
    mod.rs         panel window, state, pages, input
    render.rs      Direct2D renderer, layered surface, image/logo loading
    ui.rs          widget kit (cards, toggles, sliders, chips)
  toast.rs         bottom-centre notification window
  sound.rs         shutter sound playback and volume scaling
  flow.rs          capture -> copy/save/history/toast
  clipboard.rs     CF_DIBV5 + PNG clipboard writer
  encode.rs        PNG (sRGB) and JPEG encoding
  storage.rs       settings, history, file names, local time stamps
  retention.rs     auto-delete old saved screenshots
  state.rs         app state on the UI thread
  i18n.rs          translations
  theme.rs         colour palette
  fonts.rs         mirrors embedded Outfit files for DirectWrite
  icons.rs         Lucide icon subset table (generated)
  autostart.rs     Run registry key
  dialogs.rs       folder picker
  files.rs         open / reveal files in Explorer
locales/           en.json, tr.json
assets/            fonts, sounds, icon sources
scripts/           generators and dev helpers
build.rs, clipo.rc embed the exe icon on Windows
```

One process, one UI thread, one message loop. The overlay, panel and toast are
just windows on that thread, which keeps state simple and avoids sync bugs.

## Dev helpers

```
powershell -File scripts\dev.ps1 -Action panel        # open panel, screenshot it
powershell -File scripts\dev.ps1 -Action settings     # open settings, screenshot it
powershell -File scripts\dev.ps1 -Action fullscreen   # trigger full screen capture
powershell -File scripts\dev-overlay.ps1              # fake a drag, check the crop
```

`flyout.ps1` opens the hidden-icons flyout for tray checks, and
`tray-test.ps1` clicks the tray icon. They screenshot into
`%LOCALAPPDATA%\Temp\opencode`.

Generators (only needed when changing fonts, icons or the app icon):

```
uv run --with "fonttools==4.47.2" python scripts\gen_icons.py   # icon subset + src/icons.rs
uv run --with pillow python scripts\gen_icon.py                 # assets/icon.ico
uv run --with pillow python scripts\gen_setup_icons.py          # installer\assets\*.ico
python scripts\gen_font.py                                      # Outfit subset files
```

## Licence

MIT, see [LICENSE](LICENSE). Use it, change it, share it, or build on it freely;
just keep the copyright notice. Contributions are welcome under the same terms.

A credit ("clipo by Alper, https://github.com/alper-dev") is appreciated when
you share something built with it, but it is not required.

## Third-party assets

All are embedded in the binary.

| Asset | Source | Licence |
| --- | --- | --- |
| Outfit typeface | google/fonts | SIL Open Font License 1.1 |
| Lucide icons | lucide.dev | ISC |
| Shutter sound (camera-shutter-1-shot) | Woven SFX, assets.sfx.woven.video | CC0 1.0 |

`assets/icon.png` is the app's own icon; `assets/icon.ico` is generated from it
by `scripts/gen_icon.py`.
