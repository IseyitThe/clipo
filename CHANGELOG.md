# Changelog

All notable changes to clipo are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org).

## [0.3.0] - 2026-12-20

### Added

- **Saved size summary.** The Home panel footer shows the total disk size of
  saved images and saved videos separately.

### Fixed

- **Recording bar focus.** While the F9 pre-recording bar is open it takes
  focus, so mouse movement (including raw input and captured mouse movement)
  no longer reaches a game or app behind the dim layer. Starting a recording
  or cancelling the bar returns focus to the previous window.
- **Recording bar corners.** The bar border is now drawn inside the rounded
  shape, removing the bright corner ticks around the F9 bar.
- **F9 select menus.** The select boxes are snapped to whole device pixels,
  and their popup option list now draws its border inside the card, so the
  bottom edge stays crisp instead of showing a faint half-pixel line at 125%
  display scaling.

## [0.2.0] - 2026-12-19

### Added

- **Gaussian blur density.** Settings -> Capture shows a Gaussian density
  slider (50% default, matching the previous blur) while the Gaussian blur
  style is selected.
- **Screen recording.** `F9` (or the Record card) opens a pre-recording bar
  in the screenshot hint bar's look at the top of the monitor under the
  cursor. It has microphone and system audio switches, input and output
  device selectors (a popup list of active devices plus System default),
  a Start button, and Enter / Esc key chips. Resolution (native plus lower
  standard heights such as 1080p, 720p, 480p) and frame rate (30 or 60 fps)
  have their own selectors; choices persist. Start (or Enter) records the
  whole monitor immediately to an H.264 MP4 at the chosen resolution and
  frame rate; Esc (or `F9`) closes the bar without recording. Once recording
  starts the bar shows a red dot, elapsed timer, Stop button and `F9` chip.
  While the bar is open the monitor under the cursor gets a live dark veil
  (not a frozen screenshot); it is removed as soon as recording starts.
  The device list refreshes while the bar stays open, so plugging in
  headphones updates it without reopening. The bar fades in, switch knobs
  slide, hovers fade and the device popup fades and slides into place.
  Microphone (WASAPI shared mode) and system audio (speaker loopback) are
  mixed into one stereo AAC track at 48 kHz; both switches can be on
  together or turned off for video only. Resolution, frame rate, device
  choices and switches are remembered. The bar is excluded from the capture on Windows 10 2004 and
  later. Recordings save in `Videos\clipo` using the same name pattern,
  appear in the Recent list with duration and size, and show a toast when
  saved or if recording or audio fails.

### Changed

- **Video thumbnails.** Recent recordings in the panel history now show a
  thumbnail from the video's first frame (decoded through Media Foundation)
  instead of an MP4 placeholder.
- **Recording folder.** Recordings now save to `%USERPROFILE%\Videos\clipo`
  instead of the screenshot folder. Auto-delete covers both old screenshots
  and old MP4 recordings, and its toggle stays visible even when screenshot
  saving is off. The uninstaller's optional delete step also removes clipo
  recordings from `Videos\clipo`.
- **Fuller silent updates.** When the installed app updates itself, it also
  runs the release's setup asset in silent mode to refresh `uninstall.exe`
  and the Apps & features version.
- **Cleanup.** Removed leftover debug hooks, console output, and unused dev
  scripts.
- **Recording performance.** Frames stay in GPU memory: Windows Graphics
  Capture feeds a Media Foundation hardware H.264 encoder through
  `IMFSinkWriter` with a Direct3D 11 device manager, and resolution changes
  use a small fullscreen shader on the GPU instead of CPU scaling. If the
  GPU path cannot start it falls back to hardware transforms on CPU frames,
  then to the software H.264 encoder. WASAPI capture is event-driven rather
  than polling every few milliseconds, with automatic fallback to polling.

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
