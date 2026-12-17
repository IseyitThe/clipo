//! Screen recording: full monitor to H.264 MP4 via Windows Graphics Capture
//! and Media Foundation, with a small countdown/stop bar on the recorded
//! monitor.
//!
//! Recording always captures the whole monitor under the cursor. `F9` (or the
//! Record card) starts a 3-second countdown; `F9` again or the Stop button
//! finishes the file. The floating bar is excluded from capture.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, ValidateRect};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::capture::MonitorStream;
use crate::monitor::{self, Monitor};
use windows::Win32::Graphics::Gdi::HMONITOR;
use crate::panel::palette;
use crate::panel::render::{Font, Rect, Renderer};
use crate::panel::ui::TEXT_FAMILY;
use crate::theme::Rgba;
use crate::{i18n, panel, state, storage};

const CLASS: PCWSTR = w!("clipo.recordbar");
const TIMER: usize = 1;
const COUNTDOWN_SECS: u32 = 3;

// Bar geometry in DIPs. The layout is shared by countdown and recording, so
// the window only changes position/size when it moves to another monitor.
const BAR_W: f32 = 236.0;
const BAR_H: f32 = 56.0;
const RADIUS: f32 = 20.0;
const SURFACE_ALPHA: f32 = 0.82;
const STOP_X: f32 = 118.0;
const STOP_Y: f32 = 13.0;
const STOP_W: f32 = 68.0;
const STOP_H: f32 = 30.0;
const KEY_X: f32 = 194.0;
const KEY_Y: f32 = 17.0;
const KEY_W: f32 = 26.0;
const KEY_H: f32 = 22.0;

const FPS: u64 = 30;
const FRAME_NS: u64 = 1_000_000_000 / FPS;
const FRAME_TICKS: i64 = 10_000_000 / FPS as i64;

struct BarWindow {
    hwnd: HWND,
    renderer: Renderer,
    scale: f32,
    hover_stop: bool,
    pressed_stop: bool,
}

struct Recording {
    started: Instant,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Result<RecInfo, String>>,
    path: PathBuf,
    last_sec: u64,
}

enum Phase {
    Idle,
    Countdown {
        monitor: Monitor,
        ends: Instant,
        last_n: u32,
    },
    Recording(Recording),
}

struct Recorder {
    bar: Option<BarWindow>,
    phase: Phase,
}

struct RecInfo {
    width: u32,
    height: u32,
    duration_secs: u32,
    size_bytes: u64,
}

thread_local! {
    static RECORDER: RefCell<Option<Recorder>> = const { RefCell::new(None) };
}

fn with_rec<R>(f: impl FnOnce(&mut Recorder) -> R) -> R {
    RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(Recorder {
                bar: None,
                phase: Phase::Idle,
            });
        }
        f(guard.as_mut().expect("recorder state"))
    })
}

/// True while a recording is being encoded (not during the countdown).
pub fn is_recording() -> bool {
    RECORDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|r| matches!(r.phase, Phase::Recording(_)))
    })
}

/// True while counting down or recording; the Record card shows Stop then.
pub fn is_active() -> bool {
    RECORDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|r| !matches!(r.phase, Phase::Idle))
    })
}

/// Handle the record hotkey or the Record card: start countdown, cancel it,
/// or stop an active recording.
pub fn toggle() {
    let kind = RECORDER.with(|cell| {
        cell.borrow().as_ref().map(|r| match r.phase {
            Phase::Idle => 0u8,
            Phase::Countdown { .. } => 1,
            Phase::Recording(_) => 2,
        })
    });
    match kind {
        Some(1) => cancel_countdown(),
        Some(2) => stop_recording(false),
        _ => start_countdown(),
    }
}

/// Stop and finalize a recording before the app exits.
pub fn shutdown() {
    let kind = RECORDER.with(|cell| {
        cell.borrow().as_ref().map(|r| match r.phase {
            Phase::Idle => 0u8,
            Phase::Countdown { .. } => 1,
            Phase::Recording(_) => 2,
        })
    });
    match kind {
        Some(1) => cancel_countdown(),
        Some(2) => stop_recording(true),
        _ => {}
    }
}

fn cursor_pos() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}

fn start_countdown() {
    let Some((cx, cy)) = cursor_pos() else { return };
    let Some(monitor) = monitor::at_point(cx, cy) else {
        return;
    };
    if ensure_bar().is_none() {
        crate::controller::trace("record: could not create bar window");
        crate::toast::show(
            crate::toast::Kind::Error,
            &i18n::t("toast.record_failed"),
            None,
        );
        return;
    }
    let now = Instant::now();
    with_rec(|rec| {
        rec.phase = Phase::Countdown {
            monitor: monitor.clone(),
            ends: now + Duration::from_secs(COUNTDOWN_SECS as u64),
            last_n: COUNTDOWN_SECS,
        };
    });
    present_bar(&monitor);
    panel::refresh();
    crate::controller::trace(&format!(
        "record: countdown on monitor {:?}",
        monitor.rect
    ));
}

fn cancel_countdown() {
    let hwnd = bar_hwnd();
    with_rec(|rec| {
        rec.phase = Phase::Idle;
    });
    if let Some(hwnd) = hwnd {
        hide_bar(hwnd);
    }
    panel::refresh();
    crate::controller::trace("record: countdown cancelled");
}

fn stop_recording(silent: bool) {
    let taken = with_rec(|rec| match std::mem::replace(&mut rec.phase, Phase::Idle) {
        Phase::Recording(recording) => Some(recording),
        other => {
            rec.phase = other;
            None
        }
    });
    let Some(recording) = taken else {
        return;
    };
    let hwnd = bar_hwnd();
    if let Some(hwnd) = hwnd {
        hide_bar(hwnd);
    }
    finish_recording(recording, silent);
    panel::refresh();
}

fn finish_recording(recording: Recording, silent: bool) {
    recording.stop.store(true, Ordering::Relaxed);
    let outcome = match recording.handle.join() {
        Ok(result) => result,
        Err(_) => Err("recording thread panicked".to_string()),
    };
    match outcome {
        Ok(info) => {
            crate::controller::trace(&format!(
                "record: saved {} {}x{} {}s {} bytes",
                recording.path.display(),
                info.width,
                info.height,
                info.duration_secs,
                info.size_bytes
            ));
            let path_string = recording.path.to_string_lossy().to_string();
            let name = recording
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let limit = state::with(|s| s.settings.history_limit.max(1) as usize);
            let entry = storage::HistoryEntry {
                created: storage::chrono_like::Stamp::now().unix,
                path: path_string,
                width: info.width,
                height: info.height,
                size_bytes: info.size_bytes,
                kind: storage::HistoryKind::Recording,
                duration_secs: Some(info.duration_secs),
            };
            state::with(|s| {
                s.history.push_front(entry);
                while s.history.len() > limit {
                    s.history.pop_back();
                }
                storage::save_history(&s.history);
            });
            if !silent {
                crate::toast::show(
                    crate::toast::Kind::Success,
                    &i18n::t("toast.saved_title"),
                    Some(&name),
                );
            }
        }
        Err(error) => {
            crate::controller::trace(&format!("record: failed: {error}"));
            let _ = std::fs::remove_file(&recording.path);
            if !silent {
                crate::toast::show(
                    crate::toast::Kind::Error,
                    &i18n::t("toast.record_failed"),
                    None,
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Bar window
// ---------------------------------------------------------------------------

fn bar_hwnd() -> Option<HWND> {
    RECORDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|r| r.bar.as_ref().map(|b| b.hwnd))
    })
}

fn ensure_bar() -> Option<HWND> {
    if let Some(hwnd) = bar_hwnd() {
        return Some(hwnd);
    }
    unsafe {
        let hinstance = GetModuleHandleW(None).ok()?;
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        let created = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            CLASS,
            &HSTRING::from("clipo recording"),
            WS_POPUP,
            0,
            0,
            BAR_W as i32,
            BAR_H as i32,
            None,
            None,
            Some(hinstance.into()),
            None,
        );
        let Ok(hwnd) = created else {
            return None;
        };
        let Ok(mut renderer) = Renderer::new(hwnd) else {
            let _ = DestroyWindow(hwnd);
            return None;
        };
        renderer.set_dpi(96.0);
        renderer.resize(BAR_W as u32, BAR_H as u32);
        bar_affinity(hwnd);
        with_rec(|rec| {
            rec.bar = Some(BarWindow {
                hwnd,
                renderer,
                scale: 1.0,
                hover_stop: false,
                pressed_stop: false,
            });
        });
        Some(hwnd)
    }
}

fn present_bar(monitor: &Monitor) {
    let Some(hwnd) = ensure_bar() else { return };
    let scale = monitor.scale();
    let px_w = (BAR_W * scale).round() as i32;
    let px_h = (BAR_H * scale).round() as i32;
    let x = monitor.rect.x + (monitor.rect.w - px_w) / 2;
    let y = monitor.rect.y + (16.0 * scale).round() as i32;
    with_rec(|rec| {
        if let Some(bar) = rec.bar.as_mut() {
            bar.scale = scale;
            bar.hover_stop = false;
            bar.pressed_stop = false;
            bar.renderer.set_dpi(scale * 96.0);
            bar.renderer.resize(px_w as u32, px_h as u32);
        }
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            px_w,
            px_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        bar_affinity(hwnd);
        SetTimer(Some(hwnd), TIMER, 100, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Keep the floating bar out of the recording. Needs Windows 10 2004 or later;
/// on older builds the call fails and the bar simply stays visible in frames.
fn bar_affinity(hwnd: HWND) {
    if let Err(error) = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } {
        crate::controller::trace(&format!("record: display affinity failed: {error:?}"));
    }
}

fn hide_bar(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn point_from_lparam(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn over_stop(x: i32, y: i32) -> bool {
    RECORDER.with(|cell| {
        let guard = cell.borrow();
        let Some(rec) = guard.as_ref() else {
            return false;
        };
        let Some(bar) = rec.bar.as_ref() else {
            return false;
        };
        if !matches!(rec.phase, Phase::Recording(_)) {
            return false;
        }
        let s = bar.scale;
        let left = (STOP_X * s).round() as i32;
        let top = (STOP_Y * s).round() as i32;
        let right = ((STOP_X + STOP_W) * s).round() as i32;
        let bottom = ((STOP_Y + STOP_H) * s).round() as i32;
        x >= left && x < right && y >= top && y < bottom
    })
}

fn format_duration(total_secs: u64) -> String {
    if total_secs >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            total_secs / 3600,
            (total_secs % 3600) / 60,
            total_secs % 60
        )
    } else {
        format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
    }
}

fn paint_bar(hwnd: HWND) {
    RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(rec) = guard.as_mut() else { return };
        let Recorder { bar, phase } = rec;
        let Some(bar) = bar.as_mut() else { return };
        if bar.hwnd != hwnd {
            return;
        }
        if matches!(phase, Phase::Idle) {
            return;
        }
        let p = palette();
        let root = Rect::new(0.0, 0.0, BAR_W, BAR_H);

        bar.renderer.begin();
        bar.renderer.clear(Rgba::transparent());
        // Soft halo so the pill reads on bright and dark content.
        bar.renderer.fill_round(
            Rect::new(-2.0, -1.0, BAR_W + 4.0, BAR_H + 3.0),
            RADIUS + 2.0,
            Rgba::rgb(0x000000).alpha(0.18),
        );
        bar.renderer
            .fill_round(root, RADIUS, p.surface.alpha(SURFACE_ALPHA));
        bar.renderer
            .stroke_round(root, RADIUS, 1.0, p.border.alpha(0.16));

        // Red recording disc.
        let disc = Rect::new(16.0, (BAR_H - 24.0) / 2.0, 24.0, 24.0);
        bar.renderer.fill_round(disc, 12.0, p.danger.alpha(0.18));
        bar.renderer.fill_round(
            Rect::new(16.0 + 8.0, (BAR_H - 8.0) / 2.0, 8.0, 8.0),
            4.0,
            p.danger,
        );

        match phase {
            Phase::Countdown { ends, .. } => {
                let ms = ends.saturating_duration_since(Instant::now()).as_millis();
                let n = ((ms + 999) / 1000).clamp(1, COUNTDOWN_SECS as u128) as u32;
                let text = i18n::t("recording.starts_in").replace("{n}", &n.to_string());
                let font = Font::new(TEXT_FAMILY, 12.5).bold();
                let (_, th) = bar.renderer.measure(&text, &font, BAR_W - 66.0);
                bar.renderer.text(
                    &text,
                    font,
                    Rect::new(50.0, (BAR_H - th) / 2.0, BAR_W - 66.0, th),
                    p.text,
                );
            }
            Phase::Recording(recording) => {
                let timer = format_duration(recording.started.elapsed().as_secs());
                let timer_font = Font::new(TEXT_FAMILY, 13.0).bold();
                let (_, th) = bar.renderer.measure(&timer, &timer_font, 64.0);
                bar.renderer.text(
                    &timer,
                    timer_font,
                    Rect::new(50.0, (BAR_H - th) / 2.0, 62.0, th),
                    p.text,
                );

                let stop = i18n::t("recording.stop");
                let stop_font = Font::new(TEXT_FAMILY, 12.0).bold();
                let stop_rect = Rect::new(STOP_X, STOP_Y, STOP_W, STOP_H);
                let stop_bg = if bar.hover_stop {
                    p.accent_hover
                } else {
                    p.accent
                };
                bar.renderer.fill_round(stop_rect, STOP_H / 2.0, stop_bg);
                let (tw, th2) = bar.renderer.measure(&stop, &stop_font, STOP_W);
                bar.renderer.text(
                    &stop,
                    stop_font,
                    Rect::new(
                        STOP_X + (STOP_W - tw) / 2.0,
                        STOP_Y + (STOP_H - th2) / 2.0,
                        tw + 1.0,
                        th2,
                    ),
                    p.on_accent,
                );

                let key = "F9";
                let key_rect = Rect::new(KEY_X, KEY_Y, KEY_W, KEY_H);
                bar.renderer.fill_round(key_rect, 6.0, p.surface_active);
                let key_font = Font::new(TEXT_FAMILY, 10.5).bold();
                let (kw, kh) = bar.renderer.measure(key, &key_font, KEY_W);
                bar.renderer.text(
                    key,
                    key_font,
                    Rect::new(
                        KEY_X + (KEY_W - kw) / 2.0,
                        KEY_Y + (KEY_H - kh) / 2.0,
                        kw + 1.0,
                        kh,
                    ),
                    p.text_muted,
                );
            }
            Phase::Idle => {}
        }
        bar.renderer.end();
    });
}

enum TickAction {
    None,
    Redraw,
    Finished(Recording),
}

fn tick(hwnd: HWND) {
    let action = RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(rec) = guard.as_mut() else {
            return TickAction::None;
        };
        let mut action = TickAction::None;
        let mut ended_monitor: Option<Monitor> = None;
        let mut finished_worker = false;

        match &mut rec.phase {
            Phase::Idle => {}
            Phase::Countdown {
                monitor,
                ends,
                last_n,
            } => {
                let now = Instant::now();
                if now >= *ends {
                    ended_monitor = Some(monitor.clone());
                } else {
                    let ms = ends.saturating_duration_since(now).as_millis();
                    let n = ((ms + 999) / 1000).clamp(1, COUNTDOWN_SECS as u128) as u32;
                    if n != *last_n {
                        *last_n = n;
                        action = TickAction::Redraw;
                    }
                }
            }
            Phase::Recording(recording) => {
                if recording.handle.is_finished() {
                    finished_worker = true;
                } else {
                    let sec = recording.started.elapsed().as_secs();
                    if sec != recording.last_sec {
                        recording.last_sec = sec;
                        action = TickAction::Redraw;
                    }
                }
            }
        }

        if let Some(monitor) = ended_monitor {
            let path = state::with(|s| {
                let stamp = storage::chrono_like::Stamp::now();
                s.settings
                    .output_dir()
                    .join(s.settings.recording_name(stamp.clone()))
            });
            let include_cursor = state::with(|s| s.settings.include_cursor);
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let worker_path = path.clone();
            let hmon = monitor.hmon.0 as isize;
            let handle = std::thread::spawn(move || {
                worker(worker_path, hmon, include_cursor, worker_stop)
            });
            crate::controller::trace(&format!("record: started {}", path.display()));
            rec.phase = Phase::Recording(Recording {
                started: Instant::now(),
                stop,
                handle,
                path,
                last_sec: 0,
            });
            action = TickAction::Redraw;
        }

        if finished_worker {
            if let Phase::Recording(recording) = std::mem::replace(&mut rec.phase, Phase::Idle) {
                action = TickAction::Finished(recording);
            }
        }
        action
    });
    match action {
        TickAction::None => {}
        TickAction::Redraw => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        TickAction::Finished(recording) => {
            let hwnd_now = bar_hwnd();
            if let Some(hwnd_now) = hwnd_now {
                hide_bar(hwnd_now);
            }
            finish_recording(recording, false);
            panel::refresh();
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                paint_bar(hwnd);
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER {
                    tick(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point_from_lparam(lparam);
                let over = over_stop(x, y);
                let changed = RECORDER.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(rec) = guard.as_mut() else { return false };
                    let Some(bar) = rec.bar.as_mut() else { return false };
                    let was = bar.hover_stop;
                    bar.hover_stop = over;
                    was != over
                });
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hit_test = (lparam.0 & 0xFFFF) as u16;
                if hit_test == HTCLIENT as u16 {
                    let (x, y) = cursor_pos().unwrap_or((-1, -1));
                    let mut client = POINT { x, y };
                    let _ = ScreenToClient(hwnd, &mut client);
                    let cur = if over_stop(client.x, client.y) {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    };
                    if let Ok(c) = LoadCursorW(None, cur) {
                        let _ = SetCursor(Some(c));
                    }
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point_from_lparam(lparam);
                if over_stop(x, y) {
                    RECORDER.with(|cell| {
                        if let Some(rec) = cell.borrow_mut().as_mut() {
                            if let Some(bar) = rec.bar.as_mut() {
                                bar.pressed_stop = true;
                            }
                        }
                    });
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = point_from_lparam(lparam);
                let over = over_stop(x, y);
                let fire = RECORDER.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(rec) = guard.as_mut() else { return false };
                    let Some(bar) = rec.bar.as_mut() else { return false };
                    let pressed = std::mem::take(&mut bar.pressed_stop);
                    pressed && over
                });
                if fire {
                    let controller = state::with(|s| s.controller);
                    crate::app::Command::RecordArea.post(controller);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ---------------------------------------------------------------------------
// Capture + encode worker
// ---------------------------------------------------------------------------

fn worker(
    path: PathBuf,
    hmon: isize,
    include_cursor: bool,
    stop: Arc<AtomicBool>,
) -> Result<RecInfo, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mf_started = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.is_ok();
    if !mf_started {
        unsafe { CoUninitialize() };
        return Err("Media Foundation could not start".into());
    }
    let result = run_recording(&path, hmon, include_cursor, &stop);
    unsafe {
        let _ = MFShutdown();
        CoUninitialize();
    }
    match result {
        Ok(info) => Ok(info),
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            Err(error)
        }
    }
}

fn run_recording(
    path: &std::path::Path,
    hmon: isize,
    include_cursor: bool,
    stop: &Arc<AtomicBool>,
) -> Result<RecInfo, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let hmon = HMONITOR(hmon as *mut core::ffi::c_void);
    let mut stream = MonitorStream::open_hmon(hmon, include_cursor).map_err(|e| {
        crate::controller::trace(&format!("record: capture open failed: {e:?}"));
        "Could not open screen capture".to_string()
    })?;

    let mut bgra: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(1500);
    let (width, height) = loop {
        if stop.load(Ordering::Relaxed) {
            return Err("Stopped before the first frame".into());
        }
        match stream.grab(&mut bgra) {
            Ok(Some(dims)) => break dims,
            Ok(None) => {}
            Err(error) => {
                crate::controller::trace(&format!("record: first frame error: {error:?}"));
                return Err("Could not capture a frame".into());
            }
        }
        if Instant::now() > deadline {
            return Err("No frame arrived".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    };

    let mut sink = MfSink::new(path, width, height).map_err(|error| {
        crate::controller::trace(&format!("record: writer setup failed: {error}"));
        error
    })?;

    let start = Instant::now();
    sink.write_frame(&bgra, 0).map_err(|e| {
        crate::controller::trace(&format!("record: first write failed: {e}"));
        e
    })?;
    let mut frame_index: i64 = 1;

    while !stop.load(Ordering::Relaxed) {
        let target = start + Duration::from_nanos(frame_index as u64 * FRAME_NS);
        let now = Instant::now();
        if target > now {
            std::thread::sleep(target - now);
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match stream.grab(&mut bgra) {
            Ok(Some(dims)) if dims != (width, height) => {
                return Err("The display size changed while recording".into());
            }
            Ok(_) => {}
            Err(error) => {
                crate::controller::trace(&format!("record: grab error: {error:?}"));
                return Err("Screen capture stopped".into());
            }
        }
        let timestamp = frame_index * 10_000_000 / FPS as i64;
        sink.write_frame(&bgra, timestamp).map_err(|e| {
            crate::controller::trace(&format!("record: write failed: {e}"));
            e
        })?;
        frame_index += 1;
    }

    sink.finalize().map_err(|e| {
        crate::controller::trace(&format!("record: finalize failed: {e}"));
        e
    })?;
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    // Whole seconds elapsed, at least 1 so the history line never says 00:00.
    let duration_secs =
        ((frame_index as u64 * FRAME_NS) / 1_000_000_000).max(1) as u32;
    Ok(RecInfo {
        width,
        height,
        duration_secs,
        size_bytes,
    })
}

/// A minimal H.264 MP4 writer based on IMFSinkWriter.
struct MfSink {
    writer: IMFSinkWriter,
    sample: IMFSample,
    buffer: IMFMediaBuffer,
    stream_index: u32,
    width: u32,
    height: u32,
}

impl MfSink {
    fn new(path: &std::path::Path, width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let wide = HSTRING::from(path.to_string_lossy().to_string());
            let writer = MFCreateSinkWriterFromURL(
                &wide,
                None::<&IMFByteStream>,
                None::<&IMFAttributes>,
            )
            .map_err(|e| format!("sink writer: {e:?}"))?;

            let output = MFCreateMediaType().map_err(|e| format!("output type: {e:?}"))?;
            output
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| format!("major: {e:?}"))?;
            output
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| format!("codec: {e:?}"))?;
            let bitrate = ((width as u64 * height as u64 * 4).clamp(2_000_000, 16_000_000)) as u32;
            output
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .map_err(|e| format!("bitrate: {e:?}"))?;
            output
                .SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)
                .map_err(|e| format!("size: {e:?}"))?;
            output
                .SetUINT64(&MF_MT_FRAME_RATE, ((FPS) << 32) | 1)
                .map_err(|e| format!("rate: {e:?}"))?;
            output
                .SetUINT32(
                    &MF_MT_INTERLACE_MODE,
                    MFVideoInterlace_Progressive.0 as u32,
                )
                .map_err(|e| format!("interlace: {e:?}"))?;
            output
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)
                .map_err(|e| format!("aspect: {e:?}"))?;
            let stream_index = writer
                .AddStream(&output)
                .map_err(|e| format!("add stream: {e:?}"))?;

            let input = MFCreateMediaType().map_err(|e| format!("input type: {e:?}"))?;
            input
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| format!("input major: {e:?}"))?;
            input
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(|e| format!("input format: {e:?}"))?;
            input
                .SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)
                .map_err(|e| format!("input size: {e:?}"))?;
            input
                .SetUINT64(&MF_MT_FRAME_RATE, ((FPS) << 32) | 1)
                .map_err(|e| format!("input rate: {e:?}"))?;
            input
                .SetUINT32(
                    &MF_MT_INTERLACE_MODE,
                    MFVideoInterlace_Progressive.0 as u32,
                )
                .map_err(|e| format!("input interlace: {e:?}"))?;
            input
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)
                .map_err(|e| format!("input aspect: {e:?}"))?;
            writer
                .SetInputMediaType(stream_index, &input, None::<&IMFAttributes>)
                .map_err(|e| format!("input media type: {e:?}"))?;
            writer
                .BeginWriting()
                .map_err(|e| format!("begin writing: {e:?}"))?;

            let frame_bytes = width as usize * height as usize * 4;
            let buffer = MFCreateMemoryBuffer(frame_bytes as u32)
                .map_err(|e| format!("memory buffer: {e:?}"))?;
            let sample = MFCreateSample().map_err(|e| format!("sample: {e:?}"))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|e| format!("add buffer: {e:?}"))?;
            Ok(Self {
                writer,
                sample,
                buffer,
                stream_index,
                width,
                height,
            })
        }
    }

    fn write_frame(&mut self, bgra: &[u8], timestamp: i64) -> Result<(), String> {
        let row = self.width as usize * 4;
        let h = self.height as usize;
        if bgra.len() < row * h {
            return Err("Frame buffer too small".into());
        }
        unsafe {
            let mut data: *mut u8 = std::ptr::null_mut();
            self.buffer
                .Lock(&mut data, None, None)
                .map_err(|e| format!("lock buffer: {e:?}"))?;
            // RGB32 input to the media pipeline is bottom-up BGRA.
            for y in 0..h {
                let src = bgra.as_ptr().add(y * row);
                let dst = data.add((h - 1 - y) * row);
                std::ptr::copy_nonoverlapping(src, dst, row);
            }
            self.buffer
                .Unlock()
                .map_err(|e| format!("unlock buffer: {e:?}"))?;
            self.buffer
                .SetCurrentLength(self.frame_bytes())
                .map_err(|e| format!("buffer length: {e:?}"))?;
            self.sample
                .SetSampleTime(timestamp)
                .map_err(|e| format!("sample time: {e:?}"))?;
            self.sample
                .SetSampleDuration(FRAME_TICKS)
                .map_err(|e| format!("sample duration: {e:?}"))?;
            self.writer
                .WriteSample(self.stream_index, &self.sample)
                .map_err(|e| format!("write sample: {e:?}"))?;
        }
        Ok(())
    }

    fn frame_bytes(&self) -> u32 {
        self.width * self.height * 4
    }

    fn finalize(&self) -> Result<(), String> {
        unsafe { self.writer.Finalize() }.map_err(|e| format!("finalize: {e:?}"))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(65), "01:05");
        assert_eq!(format_duration(3600 + 61), "1:01:01");
    }
}
