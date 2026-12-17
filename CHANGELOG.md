# Changelog

All notable changes to clipo are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org).

## [0.2.0] - 2026-12-17

### Added

- **Screen recording.** `F9` (or the Record card) starts a 3-second countdown
  and records the whole monitor under the cursor to an H.264 MP4 at native
  resolution, 30 fps, video only. A small rounded bar at the top of the
  monitor shows the countdown, then a red dot, elapsed timer and a Stop
  button (`F9` also stops). The bar is excluded from the capture on Windows
  10 2004 and later. Recordings save next to screenshots using the same name
  pattern and folder, appear in the Recent list with duration and size, and
  show a toast when saved or if recording fails.

## [0.1.1] - 2026-12-17

Maintenance release.

### Changed

- Updated dependencies: `jpeg-encoder` 0.6 to 0.7.1 and `embed-resource` 2
  to 3.0.12 (build scripts updated for the new API).
- Removed the unused WebP and BMP values from the image format setting; only
  PNG and JPEG exist in the app, so nothing changes for users.
- Added a unit test for PNG and JPEG output signatures.
- Developer and repository work: GitHub issue forms, pull request template,
  security policy with private vulnerability reporting, labels, Windows CI
  workflow, and portable temp paths in the dev scripts.

## [0.1.0] - 2026-12-16

First public release: fast area and full-screen screenshots with a quick editor.

### Added

- **Area selector (`F10`).** Frozen, dimmed desktop with clear drag selection,
  window capture by click, whole-monitor capture by right click, direct full
  screen capture (`Ctrl+F10`), `Esc` to cancel, a live size pill and an icon
  hint bar that hides once a drag starts.
- **Quick editor.** Pen, arrow, rectangle, text and blur tools (`1`–`5`), five
  colours, right-click undo, `Enter` / tick to save, `Esc` to cancel. Rounded
  pill toolbar placed outside the crop (horizontal above or below, vertical on
  the sides); editing is skipped if no side fits. Move the crop with `Space` +
  drag and resize from eight handles while annotations stay pinned to the
  screen content.
- **Blur styles.** Pixelate, smooth Blur and Frosted, chosen in
  Settings → Capture.
- **Output.** Copy to clipboard and/or save to `Pictures\clipo`, PNG or JPEG
  with quality slider, filename presets, local-time file names and an optional
  auto-delete for old clipo screenshots (1–365 days).
- **Panel.** Native Direct2D tray flyout with recent history thumbnails,
  click to open, reveal in Explorer, settings page, Outfit typeface, Lucide
  icons, rounded corners, theme-aware palettes and small animations. Settings
  cover language, theme, history limit, Start with Windows, cursor, output,
  blur style, shutter sound with volume, notifications, hotkeys, update check
  and reset actions with confirmations.
- **Feedback.** Embedded shutter sound with adjustable volume (default 25%),
  and custom translucent success / error / info toasts reporting capture
  results.
- **First-run guide and hints.** Welcome guide with key chips, quick editor
  controls hint, and hover labels on editor tools.
- **Languages.** English and Turkish UI, embedded at build time.
- **Tray integration.** Left click opens the panel; right-click menu for
  capture, open panel, settings and quit.
- **Silent auto-update.** Background check of GitHub Releases with in-place
  exe swap and restart; manual **Check for updates** with last-check status in
  Settings → About.
- **Installer and uninstaller.** Small native per-user setup with Start Menu
  shortcut, Apps & Features entry, Start with Windows and launch options,
  custom artwork icons and animated UI. Uninstaller can optionally remove
  settings/history and saved screenshots.
- **Windows support.** Windows 10 version 1803 or later (tested on 2004) and
  Windows 11, per-monitor DPI aware, multi-monitor stitching.
- **Project.** MIT licence, custom About/Star links, README, contributor and
  third-party asset credits.
