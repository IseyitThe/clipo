//! Screen recording: full monitor to H.264 MP4 via Windows Graphics Capture
//! and Media Foundation, with a floating bar styled like the screenshot
//! hint bar.
//!
//! `F9` opens a pre-recording bar first. It holds microphone and system audio
//! switches, their device selectors and a Start button. Start (or Enter)
//! records immediately; the bar becomes a timer with Stop (or `F9`). Esc or
//! `F9` before Start closes the bar without recording. Microphone and system
//! audio are mixed into one AAC stereo track. The bar is never part of the
//! capture.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, ValidateRect};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::audio::{self, DeviceList, Source, CHANNELS, SAMPLE_RATE};
use crate::capture::MonitorStream;
use crate::monitor::{self, Monitor};
use crate::panel::render::{Font, Rect, Renderer};
use crate::panel::ui::TEXT_FAMILY;
use crate::theme::Rgba;
use crate::{i18n, panel, state, storage};

const CLASS: PCWSTR = w!("clipo.recordbar");
const TIMER: usize = 1;
const HOTKEY_ESC: i32 = 0x71A1;
const HOTKEY_ENTER: i32 = 0x71A2;
const WM_RECORD_START: u32 = WM_APP + 11;
const WM_REFRESH_READY: u32 = WM_APP + 12;
const WM_CANCEL_READY: u32 = WM_APP + 13;

// Geometry in DIPs, matching the screenshot hint bar.
const TOP: f32 = 34.0;
const BAR_H: f32 = 46.0;
const RADIUS: f32 = 14.0;
const PAD: f32 = 18.0;
const SWITCH_W: f32 = 30.0;
const SWITCH_H: f32 = 18.0;
const ICON: f32 = 16.0;
const GAP_SWITCH: f32 = 8.0;
const GAP_ICON: f32 = 7.0;
const GAP_LABEL: f32 = 10.0;
const GAP_CHIP: f32 = 8.0;
const DIV_GAP: f32 = 15.0;
const DIV_TOTAL: f32 = DIV_GAP * 2.0 + 1.0;
const SELECT_H: f32 = 30.0;
const CHIP_H: f32 = 24.0;
const POPUP_GAP: f32 = 6.0;
const POPUP_PAD: f32 = 8.0;
const POPUP_ROW: f32 = 30.0;
const REC_W: f32 = 240.0;

// Colours from the screenshot hint bar (dark chip, subtle ring, blue accent
// from the overlay's selection colour).
const HINT_BG: Rgba = Rgba::rgb(0x1A1A1F);
const RING: Rgba = Rgba::rgb(0x383840);
const DIVIDER: Rgba = Rgba::rgb(0x423A3A);
const LABEL: Rgba = Rgba::rgb(0xD1C9C9);
const TEXT: Rgba = Rgba::rgb(0xF2F2F5);
const DIM: Rgba = Rgba::rgb(0x8A8588);
const KEY_BG: Rgba = Rgba::rgb(0x312A2A);
const KEY_ACTIVE: Rgba = Rgba::rgb(0x34344A);
const ACCENT: Rgba = Rgba::rgb(0x6E8BFF);
const ACCENT_HOVER: Rgba = Rgba::rgb(0x829BFF);
const SWITCH_OFF: Rgba = Rgba::rgb(0x3A3A42);
const KNOB_OFF: Rgba = Rgba::rgb(0xB0AAAA);
const REC_DOT: Rgba = Rgba::rgb(0xFF5A5A);

const FPS: u64 = 30;
const FRAME_NS: u64 = 1_000_000_000 / FPS;
const FRAME_TICKS: i64 = 10_000_000 / FPS as i64;
const AUDIO_FRAMES_PER_VIDEO_FRAME: usize = (SAMPLE_RATE / FPS as u32) as usize;

const STOP_RECT_DIPS: Rect = Rect {
    left: 92.0,
    top: 8.0,
    right: 182.0,
    bottom: 38.0,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReadyHit {
    MicToggle,
    AudioToggle,
    MicSelect,
    AudioSelect,
    Start,
    Cancel,
    Device(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PopupKind {
    Mic,
    Audio,
}

struct Ready {
    monitor: Monitor,
    mic: DeviceList,
    audio: DeviceList,
    popup: Option<PopupKind>,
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
    Ready(Ready),
    Recording(Recording),
}

struct BarWindow {
    hwnd: HWND,
    renderer: Renderer,
    scale: f32,
    hits: Vec<(ReadyHit, Rect)>,
    hover: Option<ReadyHit>,
    pressed: Option<ReadyHit>,
    stop_hover: bool,
    stop_pressed: bool,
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

/// True while a recording is being encoded.
pub fn is_recording() -> bool {
    RECORDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_some_and(|r| matches!(r.phase, Phase::Recording(_)))
    })
}

/// Handle the record hotkey or the Record card: show the pre-recording bar,
/// cancel it, or stop an active recording.
pub fn toggle() {
    let kind = RECORDER.with(|cell| {
        cell.borrow().as_ref().map(|r| match r.phase {
            Phase::Idle => 0u8,
            Phase::Ready(_) => 1,
            Phase::Recording(_) => 2,
        })
    });
    match kind {
        Some(1) => cancel_ready(),
        Some(2) => stop_recording(false),
        _ => show_ready(),
    }
}

/// Stop and finalize a recording before the app exits.
pub fn shutdown() {
    let kind = RECORDER.with(|cell| {
        cell.borrow().as_ref().map(|r| match r.phase {
            Phase::Idle => 0u8,
            Phase::Ready(_) => 1,
            Phase::Recording(_) => 2,
        })
    });
    match kind {
        Some(1) => cancel_ready(),
        Some(2) => stop_recording(true),
        _ => {}
    }
}

fn cursor_pos() -> Option<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x, p.y))
}

// ---------------------------------------------------------------------------
// Ready (pre-recording) phase
// ---------------------------------------------------------------------------

fn show_ready() {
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
    let mic = audio::devices(Source::Microphone);
    let audio = audio::devices(Source::SystemAudio);
    with_rec(|rec| {
        rec.phase = Phase::Ready(Ready {
            monitor: monitor.clone(),
            mic,
            audio,
            popup: None,
        });
    });
    refresh_ready_window(true);
    register_ready_hotkeys();
    panel::refresh();
    crate::controller::trace(&format!(
        "record: ready on monitor {:?} (mic devices {}, audio devices {})",
        monitor.rect,
        RECORDER.with(|cell| {
            cell.borrow().as_ref().map_or(0, |r| match &r.phase {
                Phase::Ready(ready) => ready.mic.devices.len(),
                _ => 0,
            })
        }),
        RECORDER.with(|cell| {
            cell.borrow().as_ref().map_or(0, |r| match &r.phase {
                Phase::Ready(ready) => ready.audio.devices.len(),
                _ => 0,
            })
        })
    ));
}

fn cancel_ready() {
    let hwnd = bar_hwnd();
    unregister_ready_hotkeys();
    let was_ready = RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(rec) = guard.as_mut() else {
            return false;
        };
        if matches!(rec.phase, Phase::Ready(_)) {
            rec.phase = Phase::Idle;
            true
        } else {
            false
        }
    });
    if was_ready {
        if let Some(hwnd) = hwnd {
            hide_bar(hwnd);
        }
        panel::refresh();
        crate::controller::trace("record: ready cancelled");
    }
}

fn refresh_ready_window(show: bool) {
    let info = RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let rec = guard.as_mut()?;
        let bar = rec.bar.as_mut()?;
        let Phase::Ready(ready) = &rec.phase else {
            return None;
        };
        let scale = ready.monitor.scale();
        let monitor_dip_w = ready.monitor.rect.w as f32 / scale;
        let metrics = ready_metrics(&mut bar.renderer, monitor_dip_w);
        let popup_h = if ready.popup.is_some() {
            POPUP_GAP + POPUP_PAD * 2.0 + popup_rows(ready) as f32 * POPUP_ROW
        } else {
            0.0
        };
        let total_h = BAR_H + popup_h;
        let px_w = (metrics.bar_w * scale).round().max(1.0) as i32;
        let px_h = (total_h * scale).round().max(1.0) as i32;
        bar.scale = scale;
        bar.renderer.set_dpi(scale * 96.0);
        bar.renderer.resize(px_w as u32, px_h as u32);
        let x = ready.monitor.rect.x + (ready.monitor.rect.w - px_w) / 2;
        let y = ready.monitor.rect.y + (TOP * scale).round() as i32;
        Some((bar.hwnd, x, y, px_w, px_h))
    });
    let Some((hwnd, x, y, px_w, px_h)) = info else {
        return;
    };
    unsafe {
        let flags = if show {
            SWP_NOACTIVATE | SWP_SHOWWINDOW
        } else {
            SWP_NOACTIVATE
        };
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, px_w, px_h, flags);
        bar_affinity(hwnd);
        let _ = KillTimer(Some(hwnd), TIMER);
        if show {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn popup_rows(ready: &Ready) -> usize {
    let devices = match ready.popup {
        Some(PopupKind::Mic) => &ready.mic.devices,
        Some(PopupKind::Audio) => &ready.audio.devices,
        None => return 0,
    };
    1 + devices.len().min(9)
}

fn register_ready_hotkeys() {
    let Some(hwnd) = bar_hwnd() else { return };
    unsafe {
        let mods = HOT_KEY_MODIFIERS(MOD_NOREPEAT.0);
        if let Err(error) = RegisterHotKey(Some(hwnd), HOTKEY_ESC, mods, 0x1B) {
            crate::controller::trace(&format!("record: Esc hotkey failed: {error:?}"));
        }
        if let Err(error) = RegisterHotKey(Some(hwnd), HOTKEY_ENTER, mods, 0x0D) {
            crate::controller::trace(&format!("record: Enter hotkey failed: {error:?}"));
        }
    }
}

fn unregister_ready_hotkeys() {
    if let Some(hwnd) = bar_hwnd() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ESC);
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ENTER);
        }
    }
}

fn update_saved(f: impl FnOnce(&mut storage::Settings)) {
    state::with(|s| {
        f(&mut s.settings);
        storage::save_settings(&s.settings);
    });
}

fn current_device<'a>(list: &'a DeviceList, saved: &str) -> Option<&'a audio::DeviceInfo> {
    if !saved.trim().is_empty() {
        if let Some(device) = list.devices.iter().find(|d| d.id == saved) {
            return Some(device);
        }
    }
    let default = list.default_id.as_deref();
    default
        .and_then(|id| list.devices.iter().find(|d| d.id == id))
        .or_else(|| list.devices.first())
}

fn post_to_bar(hwnd: HWND, message: u32) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
    }
}

fn ready_click(hwnd: HWND, hit: ReadyHit) {
    match hit {
        ReadyHit::MicToggle => {
            update_saved(|s| s.record_mic = !s.record_mic);
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        ReadyHit::AudioToggle => {
            update_saved(|s| s.record_system_audio = !s.record_system_audio);
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        ReadyHit::MicSelect | ReadyHit::AudioSelect => {
            let kind = if matches!(hit, ReadyHit::MicSelect) {
                PopupKind::Mic
            } else {
                PopupKind::Audio
            };
            let currently_same = RECORDER.with(|cell| {
                cell.borrow().as_ref().is_some_and(|rec| match &rec.phase {
                    Phase::Ready(ready) => ready.popup == Some(kind),
                    _ => false,
                })
            });
            if currently_same {
                with_rec(|rec| {
                    if let Phase::Ready(ready) = &mut rec.phase {
                        ready.popup = None;
                    }
                });
            } else {
                // Refresh the endpoint list when the menu opens, so a device
                // plugged in after F9 is offered too.
                let refreshed = match kind {
                    PopupKind::Mic => audio::devices(Source::Microphone),
                    PopupKind::Audio => audio::devices(Source::SystemAudio),
                };
                with_rec(|rec| {
                    if let Phase::Ready(ready) = &mut rec.phase {
                        ready.popup = Some(kind);
                        match kind {
                            PopupKind::Mic => ready.mic = refreshed,
                            PopupKind::Audio => ready.audio = refreshed,
                        }
                    }
                });
            }
            post_to_bar(hwnd, WM_REFRESH_READY);
        }
        ReadyHit::Start => post_to_bar(hwnd, WM_RECORD_START),
        ReadyHit::Cancel => post_to_bar(hwnd, WM_CANCEL_READY),
        ReadyHit::Device(row) => {
            let (kind, chosen) = RECORDER.with(|cell| {
                let guard = cell.borrow();
                let Some(rec) = guard.as_ref() else {
                    return (None, String::new());
                };
                let Phase::Ready(ready) = &rec.phase else {
                    return (None, String::new());
                };
                let Some(kind) = ready.popup else {
                    return (None, String::new());
                };
                let devices = match kind {
                    PopupKind::Mic => &ready.mic.devices,
                    PopupKind::Audio => &ready.audio.devices,
                };
                if row == 0 {
                    (Some(kind), String::new())
                } else {
                    let id = devices
                        .get(row - 1)
                        .map(|d| d.id.clone())
                        .unwrap_or_default();
                    (Some(kind), id)
                }
            });
            let Some(kind) = kind else { return };
            update_saved(|s| match kind {
                PopupKind::Mic => s.record_mic_device = chosen,
                PopupKind::Audio => s.record_output_device = chosen,
            });
            with_rec(|rec| {
                if let Phase::Ready(ready) = &mut rec.phase {
                    ready.popup = None;
                }
            });
            post_to_bar(hwnd, WM_REFRESH_READY);
        }
    }
}

// ---------------------------------------------------------------------------
// Recording start / stop
// ---------------------------------------------------------------------------

struct AudioConfig {
    mic: bool,
    audio: bool,
    mic_device: String,
    audio_device: String,
}

fn begin_recording() {
    let Some(monitor) = RECORDER.with(|cell| {
        cell.borrow().as_ref().and_then(|rec| match &rec.phase {
            Phase::Ready(ready) => Some(ready.monitor.clone()),
            _ => None,
        })
    }) else {
        return;
    };
    let settings = state::with(|s| s.settings.clone());
    let stamp = storage::chrono_like::Stamp::now();
    let path = settings.output_dir().join(settings.recording_name(stamp));
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker_path = path.clone();
    let hmon = monitor.hmon.0 as isize;
    let include_cursor = settings.include_cursor;
    let audio_cfg = AudioConfig {
        mic: settings.record_mic,
        audio: settings.record_system_audio,
        mic_device: settings.record_mic_device.clone(),
        audio_device: settings.record_output_device.clone(),
    };
    let handle = std::thread::spawn(move || {
        worker(worker_path, hmon, include_cursor, audio_cfg, worker_stop)
    });
    unregister_ready_hotkeys();
    with_rec(|rec| {
        rec.phase = Phase::Recording(Recording {
            started: Instant::now(),
            stop,
            handle,
            path: path.clone(),
            last_sec: 0,
        });
    });
    show_recording_bar(&monitor);
    crate::controller::trace(&format!(
        "record: started {} (mic={} audio={})",
        path.display(),
        settings.record_mic,
        settings.record_system_audio
    ));
}

fn show_recording_bar(monitor: &Monitor) {
    let info = RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let rec = guard.as_mut()?;
        let bar = rec.bar.as_mut()?;
        let Phase::Recording(_) = &rec.phase else {
            return None;
        };
        let scale = monitor.scale();
        let px_w = (REC_W * scale).round().max(1.0) as i32;
        let px_h = (BAR_H * scale).round().max(1.0) as i32;
        bar.scale = scale;
        bar.hover = None;
        bar.pressed = None;
        bar.stop_hover = false;
        bar.stop_pressed = false;
        bar.renderer.set_dpi(scale * 96.0);
        bar.renderer.resize(px_w as u32, px_h as u32);
        let x = monitor.rect.x + (monitor.rect.w - px_w) / 2;
        let y = monitor.rect.y + (TOP * scale).round() as i32;
        Some((bar.hwnd, x, y, px_w, px_h))
    });
    let Some((hwnd, x, y, px_w, px_h)) = info else {
        return;
    };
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
        bar_affinity(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER, 100, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn stop_recording(silent: bool) {
    let taken = RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(rec) = guard.as_mut() else {
            return None;
        };
        match std::mem::replace(&mut rec.phase, Phase::Idle) {
            Phase::Recording(recording) => Some(recording),
            other => {
                rec.phase = other;
                None
            }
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
                let key = if error.starts_with("audio") {
                    "toast.audio_failed"
                } else {
                    "toast.record_failed"
                };
                crate::toast::show(crate::toast::Kind::Error, &i18n::t(key), None);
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
            REC_W as i32,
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
        renderer.resize(REC_W as u32, BAR_H as u32);
        bar_affinity(hwnd);
        with_rec(|rec| {
            rec.bar = Some(BarWindow {
                hwnd,
                renderer,
                scale: 1.0,
                hits: Vec::new(),
                hover: None,
                pressed: None,
                stop_hover: false,
                stop_pressed: false,
            });
        });
        Some(hwnd)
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

fn dip_point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let (px, py) = point_from_lparam(lparam);
    let scale = RECORDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|r| r.bar.as_ref().map(|b| b.scale))
            .unwrap_or(1.0)
    });
    let _ = hwnd;
    (px as f32 / scale, py as f32 / scale)
}

fn hit_at_ready(bar: &BarWindow, x: f32, y: f32) -> Option<ReadyHit> {
    bar.hits
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
        .map(|(hit, _)| *hit)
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
        match &mut rec.phase {
            Phase::Idle | Phase::Ready(_) => TickAction::None,
            Phase::Recording(recording) => {
                if recording.handle.is_finished() {
                    if let Phase::Recording(recording) =
                        std::mem::replace(&mut rec.phase, Phase::Idle)
                    {
                        return TickAction::Finished(recording);
                    }
                    TickAction::None
                } else {
                    let sec = recording.started.elapsed().as_secs();
                    if sec != recording.last_sec {
                        recording.last_sec = sec;
                        TickAction::Redraw
                    } else {
                        TickAction::None
                    }
                }
            }
        }
    });
    match action {
        TickAction::None => {}
        TickAction::Redraw => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        TickAction::Finished(recording) => {
            if let Some(hwnd) = bar_hwnd() {
                hide_bar(hwnd);
            }
            finish_recording(recording, false);
            panel::refresh();
        }
    }
}

fn paint_bar(hwnd: HWND) {
    let settings = state::with(|s| s.settings.clone());
    RECORDER.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(rec) = guard.as_mut() else { return };
        let Recorder { bar, phase } = rec;
        let Some(bar) = bar.as_mut() else { return };
        if bar.hwnd != hwnd {
            return;
        }
        match phase {
            Phase::Idle => {}
            Phase::Ready(ready) => {
                let monitor_dip_w = ready.monitor.rect.w as f32 / ready.monitor.scale();
                let metrics = ready_metrics(&mut bar.renderer, monitor_dip_w);
                let hover = bar.hover;
                let (hits, _) = draw_ready(&mut bar.renderer, ready, &settings, &metrics, hover);
                bar.hits = hits;
            }
            Phase::Recording(recording) => {
                draw_recording(
                    &mut bar.renderer,
                    recording,
                    bar.stop_hover,
                    bar.stop_pressed,
                );
            }
        }
    });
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
            WM_HOTKEY => {
                match wparam.0 as i32 {
                    HOTKEY_ESC => {
                        let popup_open = RECORDER.with(|cell| {
                            cell.borrow().as_ref().is_some_and(|rec| match &rec.phase {
                                Phase::Ready(ready) => ready.popup.is_some(),
                                _ => false,
                            })
                        });
                        if popup_open {
                            with_rec(|rec| {
                                if let Phase::Ready(ready) = &mut rec.phase {
                                    ready.popup = None;
                                }
                            });
                            post_to_bar(hwnd, WM_REFRESH_READY);
                        } else {
                            post_to_bar(hwnd, WM_CANCEL_READY);
                        }
                    }
                    HOTKEY_ENTER => {
                        post_to_bar(hwnd, WM_RECORD_START);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = dip_point(hwnd, lparam);
                let changed = RECORDER.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(rec) = guard.as_mut() else {
                        return false;
                    };
                    let Some(bar) = rec.bar.as_mut() else {
                        return false;
                    };
                    match &rec.phase {
                        Phase::Ready(_) => {
                            let hit = hit_at_ready(bar, x, y);
                            let changed = bar.hover != hit;
                            bar.hover = hit;
                            changed
                        }
                        Phase::Recording(_) => {
                            let over = STOP_RECT_DIPS.contains(x, y);
                            let changed = bar.stop_hover != over;
                            bar.stop_hover = over;
                            changed
                        }
                        Phase::Idle => false,
                    }
                });
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hit_test = (lparam.0 & 0xFFFF) as u16;
                if hit_test == HTCLIENT as u16 {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(hwnd, &mut p);
                    let over = RECORDER.with(|cell| {
                        let guard = cell.borrow();
                        let Some(rec) = guard.as_ref() else {
                            return false;
                        };
                        let Some(bar) = rec.bar.as_ref() else {
                            return false;
                        };
                        let x = p.x as f32 / bar.scale;
                        let y = p.y as f32 / bar.scale;
                        match &rec.phase {
                            Phase::Ready(_) => hit_at_ready(bar, x, y).is_some(),
                            Phase::Recording(_) => STOP_RECT_DIPS.contains(x, y),
                            Phase::Idle => false,
                        }
                    });
                    let cursor_id = if over { IDC_HAND } else { IDC_ARROW };
                    if let Ok(cursor) = LoadCursorW(None, cursor_id) {
                        let _ = SetCursor(Some(cursor));
                    }
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = dip_point(hwnd, lparam);
                RECORDER.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(rec) = guard.as_mut() else { return };
                    let Some(bar) = rec.bar.as_mut() else { return };
                    match &rec.phase {
                        Phase::Ready(_) => {
                            bar.pressed = hit_at_ready(bar, x, y);
                        }
                        Phase::Recording(_) => {
                            if STOP_RECT_DIPS.contains(x, y) {
                                bar.stop_pressed = true;
                            }
                        }
                        Phase::Idle => {}
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = dip_point(hwnd, lparam);
                let ready_hit = RECORDER.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(rec) = guard.as_mut() else {
                        return None;
                    };
                    let Some(bar) = rec.bar.as_mut() else {
                        return None;
                    };
                    match &rec.phase {
                        Phase::Ready(_) => {
                            let pressed = bar.pressed.take();
                            let current = hit_at_ready(bar, x, y);
                            if pressed.is_some() && pressed == current {
                                current
                            } else {
                                None
                            }
                        }
                        Phase::Recording(_) => {
                            let pressed = std::mem::take(&mut bar.stop_pressed);
                            if pressed && STOP_RECT_DIPS.contains(x, y) {
                                let controller = state::with(|s| s.controller);
                                crate::app::Command::RecordArea.post(controller);
                            }
                            None
                        }
                        Phase::Idle => None,
                    }
                });
                if let Some(hit) = ready_hit {
                    ready_click(hwnd, hit);
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_RECORD_START => {
                begin_recording();
                LRESULT(0)
            }
            WM_REFRESH_READY => {
                refresh_ready_window(false);
                LRESULT(0)
            }
            WM_CANCEL_READY => {
                cancel_ready();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn label_font() -> Font {
    Font::new(TEXT_FAMILY, 13.0)
}

fn selector_font() -> Font {
    Font::new(TEXT_FAMILY, 12.0)
}

fn key_font() -> Font {
    Font::new(TEXT_FAMILY, 12.0).bold()
}

fn bold_font() -> Font {
    Font::new(TEXT_FAMILY, 13.0).bold()
}

fn draw_label(
    renderer: &mut Renderer,
    text: &str,
    font: &Font,
    x: f32,
    center_y: f32,
    color: Rgba,
) -> f32 {
    let (w, h) = renderer.measure(text, font, 10_000.0);
    renderer.text(
        text,
        font.clone(),
        Rect::new(x, center_y - h / 2.0, w + 1.0, h + 1.0),
        color,
    );
    w
}

fn draw_key_chip(renderer: &mut Renderer, rect: Rect, text: &str) {
    renderer.fill_round(rect, 7.0, KEY_BG);
    let font = key_font();
    let (w, h) = renderer.measure(text, &font, 10_000.0);
    renderer.text(
        text,
        font,
        Rect::new(
            rect.left + (rect.width() - w) / 2.0,
            rect.top + (rect.height() - h) / 2.0,
            w + 1.0,
            h + 1.0,
        ),
        TEXT,
    );
}

fn draw_switch(renderer: &mut Renderer, rect: Rect, on: bool) {
    renderer.fill_round(
        rect,
        rect.height() / 2.0,
        if on { ACCENT } else { SWITCH_OFF },
    );
    let knob = rect.height() - 4.0;
    let knob_x = if on {
        rect.right - knob - 2.0
    } else {
        rect.left + 2.0
    };
    renderer.fill_round(
        Rect::new(knob_x, rect.top + 2.0, knob, knob),
        knob / 2.0,
        if on { TEXT } else { KNOB_OFF },
    );
}

fn fit_text(renderer: &mut Renderer, text: &str, font: &Font, max_w: f32) -> String {
    let (w, _) = renderer.measure(text, font, 10_000.0);
    if w <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let (cw, _) = renderer.measure(&candidate, font, 10_000.0);
        if cw <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push('…');
    out
}

fn draw_selector(
    renderer: &mut Renderer,
    rect: Rect,
    text: &str,
    empty: bool,
    open: bool,
    hovered: bool,
) {
    let bg = if open {
        KEY_ACTIVE
    } else if hovered {
        Rgba::rgb(0x3B3338)
    } else {
        KEY_BG
    };
    renderer.fill_round(rect, 8.0, bg);
    let font = selector_font();
    let max_text = (rect.width() - 34.0).max(10.0);
    let label = fit_text(renderer, text, &font, max_text);
    let (w, h) = renderer.measure(&label, &font, 10_000.0);
    renderer.text(
        &label,
        font,
        Rect::new(
            rect.left + 10.0,
            rect.top + (rect.height() - h) / 2.0,
            w + 1.0,
            h + 1.0,
        ),
        if empty { DIM } else { TEXT },
    );
    renderer.icon(
        "chevron-down",
        Rect::new(
            rect.right - 8.0 - 12.0,
            rect.top + (rect.height() - 12.0) / 2.0,
            12.0,
            12.0,
        ),
        12.0,
        LABEL,
    );
}

fn draw_divider(renderer: &mut Renderer, x: f32, center_y: f32) -> f32 {
    renderer.fill(
        Rect::new(x + DIV_GAP, center_y - 9.0, 1.0, 18.0),
        DIVIDER,
    );
    x + DIV_TOTAL
}

struct ReadyMetrics {
    bar_w: f32,
    select_w: f32,
    mic_label_w: f32,
    audio_label_w: f32,
    start_w: f32,
    enter_w: f32,
    esc_w: f32,
}

fn ready_metrics(renderer: &mut Renderer, monitor_dip_w: f32) -> ReadyMetrics {
    let label = label_font();
    let (mic_label_w, _) = renderer.measure(&i18n::t("record_bar.mic"), &label, 10_000.0);
    let (audio_label_w, _) = renderer.measure(&i18n::t("record_bar.audio"), &label, 10_000.0);
    let (start_text_w, _) = renderer.measure(&i18n::t("record_bar.start"), &bold_font(), 10_000.0);
    let (cancel_w, _) = renderer.measure(&i18n::t("record_bar.cancel"), &label, 10_000.0);
    let (enter_text_w, _) = renderer.measure("Enter", &key_font(), 10_000.0);
    let (esc_text_w, _) = renderer.measure("Esc", &key_font(), 10_000.0);
    let mic_fixed = SWITCH_W + GAP_SWITCH + ICON + GAP_ICON + mic_label_w + GAP_LABEL;
    let audio_fixed = SWITCH_W + GAP_SWITCH + ICON + GAP_ICON + audio_label_w + GAP_LABEL;
    let start_w = 12.0 + 13.0 + 5.0 + start_text_w + 12.0;
    let enter_w = enter_text_w + 16.0;
    let esc_w = esc_text_w + 16.0;
    let base = PAD * 2.0
        + mic_fixed
        + audio_fixed
        + 3.0 * DIV_TOTAL
        + start_w
        + GAP_CHIP
        + enter_w
        + esc_w
        + GAP_CHIP
        + cancel_w;
    let available = (monitor_dip_w - 32.0).max(420.0);
    let select_w = ((available - base) / 2.0).clamp(70.0, 150.0);
    let _ = cancel_w;
    ReadyMetrics {
        bar_w: base + 2.0 * select_w,
        select_w,
        mic_label_w,
        audio_label_w,
        start_w,
        enter_w,
        esc_w,
    }
}

fn draw_ready(
    renderer: &mut Renderer,
    ready: &Ready,
    settings: &storage::Settings,
    m: &ReadyMetrics,
    hover: Option<ReadyHit>,
) -> (Vec<(ReadyHit, Rect)>, ()) {
    let mut hits = Vec::new();
    let mid = BAR_H / 2.0;
    renderer.begin();
    renderer.clear(Rgba::transparent());
    renderer.fill_round(
        Rect::new(-1.0, -1.0, m.bar_w + 2.0, BAR_H + 2.0),
        RADIUS + 1.0,
        RING,
    );
    renderer.fill_round(Rect::new(0.0, 0.0, m.bar_w, BAR_H), RADIUS, HINT_BG);

    let mut x = PAD;

    // Microphone group.
    let mic_switch = Rect::new(x, mid - SWITCH_H / 2.0, SWITCH_W, SWITCH_H);
    draw_switch(renderer, mic_switch, settings.record_mic);
    hits.push((
        ReadyHit::MicToggle,
        Rect::new(x - 4.0, mid - 14.0, SWITCH_W + 8.0, 28.0),
    ));
    x += SWITCH_W + GAP_SWITCH;
    renderer.icon(
        "mic",
        Rect::new(x, mid - ICON / 2.0, ICON, ICON),
        ICON,
        if settings.record_mic { TEXT } else { DIM },
    );
    x += ICON + GAP_ICON;
    draw_label(
        renderer,
        &i18n::t("record_bar.mic"),
        &label_font(),
        x,
        mid,
        if settings.record_mic { LABEL } else { DIM },
    );
    x += m.mic_label_w + GAP_LABEL;
    let mic_sel = Rect::new(x, mid - SELECT_H / 2.0, m.select_w, SELECT_H);
    let mic_saved = settings.record_mic_device.as_str();
    let mic_device = current_device(&ready.mic, mic_saved);
    let mic_text = mic_device
        .map(|d| d.name.clone())
        .unwrap_or_else(|| i18n::t("record_bar.no_devices"));
    draw_selector(
        renderer,
        mic_sel,
        &mic_text,
        ready.mic.devices.is_empty(),
        ready.popup == Some(PopupKind::Mic),
        hover == Some(ReadyHit::MicSelect),
    );
    hits.push((ReadyHit::MicSelect, mic_sel));
    x += m.select_w;
    x = draw_divider(renderer, x, mid);

    // System audio group.
    let audio_switch = Rect::new(x, mid - SWITCH_H / 2.0, SWITCH_W, SWITCH_H);
    draw_switch(renderer, audio_switch, settings.record_system_audio);
    hits.push((
        ReadyHit::AudioToggle,
        Rect::new(x - 4.0, mid - 14.0, SWITCH_W + 8.0, 28.0),
    ));
    x += SWITCH_W + GAP_SWITCH;
    renderer.icon(
        "volume-2",
        Rect::new(x, mid - ICON / 2.0, ICON, ICON),
        ICON,
        if settings.record_system_audio {
            TEXT
        } else {
            DIM
        },
    );
    x += ICON + GAP_ICON;
    draw_label(
        renderer,
        &i18n::t("record_bar.audio"),
        &label_font(),
        x,
        mid,
        if settings.record_system_audio {
            LABEL
        } else {
            DIM
        },
    );
    x += m.audio_label_w + GAP_LABEL;
    let audio_sel = Rect::new(x, mid - SELECT_H / 2.0, m.select_w, SELECT_H);
    let audio_saved = settings.record_output_device.as_str();
    let audio_device = current_device(&ready.audio, audio_saved);
    let audio_text = audio_device
        .map(|d| d.name.clone())
        .unwrap_or_else(|| i18n::t("record_bar.no_devices"));
    draw_selector(
        renderer,
        audio_sel,
        &audio_text,
        ready.audio.devices.is_empty(),
        ready.popup == Some(PopupKind::Audio),
        hover == Some(ReadyHit::AudioSelect),
    );
    hits.push((ReadyHit::AudioSelect, audio_sel));
    x += m.select_w;
    x = draw_divider(renderer, x, mid);

    // Start + Enter.
    let start_rect = Rect::new(x, mid - 16.0, m.start_w, 32.0);
    renderer.fill_round(
        start_rect,
        16.0,
        if hover == Some(ReadyHit::Start) {
            ACCENT_HOVER
        } else {
            ACCENT
        },
    );
    renderer.icon(
        "play",
        Rect::new(start_rect.left + 12.0, mid - 6.5, 13.0, 13.0),
        13.0,
        TEXT,
    );
    draw_label(
        renderer,
        &i18n::t("record_bar.start"),
        &bold_font(),
        start_rect.left + 12.0 + 13.0 + 5.0,
        mid,
        TEXT,
    );
    hits.push((ReadyHit::Start, start_rect));
    x = start_rect.right + GAP_CHIP;
    let enter_rect = Rect::new(x, mid - CHIP_H / 2.0, m.enter_w, CHIP_H);
    draw_key_chip(renderer, enter_rect, "Enter");
    x += m.enter_w;
    x = draw_divider(renderer, x, mid);

    // Esc + Cancel.
    let esc_rect = Rect::new(x, mid - CHIP_H / 2.0, m.esc_w, CHIP_H);
    draw_key_chip(renderer, esc_rect, "Esc");
    x += m.esc_w + GAP_CHIP;
    let cancel_color = if hover == Some(ReadyHit::Cancel) {
        TEXT
    } else {
        LABEL
    };
    let cancel_w = draw_label(
        renderer,
        &i18n::t("record_bar.cancel"),
        &label_font(),
        x,
        mid,
        cancel_color,
    );
    hits.push((
        ReadyHit::Cancel,
        Rect::new(
            esc_rect.left - 4.0,
            mid - 14.0,
            x + cancel_w + 8.0 - (esc_rect.left - 4.0),
            28.0,
        ),
    ));

    // Device list popup.
    if let Some(kind) = ready.popup {
        let (devices, default_id, saved) = match kind {
            PopupKind::Mic => (
                &ready.mic.devices,
                ready.mic.default_id.as_deref(),
                settings.record_mic_device.as_str(),
            ),
            PopupKind::Audio => (
                &ready.audio.devices,
                ready.audio.default_id.as_deref(),
                settings.record_output_device.as_str(),
            ),
        };
        let rows = 1 + devices.len().min(9);
        let popup_w = 320.0f32.min((m.bar_w - 16.0).max(160.0));
        let popup_h = POPUP_PAD * 2.0 + rows as f32 * POPUP_ROW;
        let anchor_left = match kind {
            PopupKind::Mic => mic_sel.left,
            PopupKind::Audio => audio_sel.right - popup_w,
        };
        let left = anchor_left.clamp(8.0, (m.bar_w - popup_w - 8.0).max(8.0));
        let top = BAR_H + POPUP_GAP;
        let card = Rect::new(left, top, popup_w, popup_h);
        renderer.fill_round(
            Rect::new(card.left - 1.0, card.top - 1.0, card.width() + 2.0, card.height() + 2.0),
            13.0,
            RING,
        );
        renderer.fill_round(card, 12.0, HINT_BG);

        let saved_valid = !saved.trim().is_empty() && devices.iter().any(|d| d.id == saved);
        let selected_id = if saved_valid { Some(saved) } else { None };
        let default_selected = !saved_valid;
        let default_label = match default_id.and_then(|id| devices.iter().find(|d| d.id == id)) {
            Some(device) => format!("{} - {}", i18n::t("record_bar.default"), device.name),
            None => i18n::t("record_bar.default"),
        };
        let font = selector_font();
        let label_max = (popup_w - 12.0 - 48.0).max(40.0);
        for index in 0..rows {
            let row = Rect::new(
                left + 6.0,
                top + POPUP_PAD + index as f32 * POPUP_ROW,
                popup_w - 12.0,
                POPUP_ROW - 2.0,
            );
            if hover == Some(ReadyHit::Device(index)) {
                renderer.fill_round(row, 8.0, KEY_BG);
            }
            let (raw, selected) = if index == 0 {
                (default_label.as_str(), default_selected)
            } else {
                let device = &devices[index - 1];
                (device.name.as_str(), Some(device.id.as_str()) == selected_id)
            };
            let label = fit_text(renderer, raw, &font, label_max);
            let (w, h) = renderer.measure(&label, &font, 10_000.0);
            renderer.text(
                &label,
                font.clone(),
                Rect::new(
                    row.left + 10.0,
                    row.top + (row.height() - h) / 2.0,
                    w + 1.0,
                    h + 1.0,
                ),
                TEXT,
            );
            if selected {
                renderer.icon(
                    "check",
                    Rect::new(
                        row.right - 28.0,
                        row.top + (row.height() - 14.0) / 2.0,
                        14.0,
                        14.0,
                    ),
                    14.0,
                    ACCENT,
                );
            }
            hits.push((ReadyHit::Device(index), row));
        }
    }

    renderer.end();
    (hits, ())
}

fn draw_recording(renderer: &mut Renderer, recording: &Recording, stop_hover: bool, stop_pressed: bool) {
    let mid = BAR_H / 2.0;
    renderer.begin();
    renderer.clear(Rgba::transparent());
    renderer.fill_round(
        Rect::new(-1.0, -1.0, REC_W + 2.0, BAR_H + 2.0),
        RADIUS + 1.0,
        RING,
    );
    renderer.fill_round(Rect::new(0.0, 0.0, REC_W, BAR_H), RADIUS, HINT_BG);

    renderer.fill_round(Rect::new(18.0, mid - 5.0, 10.0, 10.0), 5.0, REC_DOT);
    let timer = format_duration(recording.started.elapsed().as_secs());
    draw_label(
        renderer,
        &timer,
        &Font::new(TEXT_FAMILY, 13.0).bold(),
        38.0,
        mid,
        TEXT,
    );

    let stop_color = if stop_pressed {
        ACCENT
    } else if stop_hover {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    renderer.fill_round(STOP_RECT_DIPS, 15.0, stop_color);
    renderer.icon(
        "square",
        Rect::new(STOP_RECT_DIPS.left + 12.0, mid - 5.5, 11.0, 11.0),
        11.0,
        TEXT,
    );
    draw_label(
        renderer,
        &i18n::t("recording.stop"),
        &bold_font(),
        STOP_RECT_DIPS.left + 29.0,
        mid,
        TEXT,
    );
    draw_key_chip(renderer, Rect::new(190.0, 11.0, 30.0, CHIP_H), "F9");
    renderer.end();
}

// ---------------------------------------------------------------------------
// Audio capture and mixing
// ---------------------------------------------------------------------------

struct AudioSet {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
    mic_rx: Option<Receiver<Vec<i16>>>,
    sys_rx: Option<Receiver<Vec<i16>>>,
    mic_pending: VecDeque<i16>,
    sys_pending: VecDeque<i16>,
}

impl AudioSet {
    fn start(mic: Option<String>, audio: Option<String>) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut set = Self {
            stop: Arc::clone(&stop),
            handles: Vec::new(),
            mic_rx: None,
            sys_rx: None,
            mic_pending: VecDeque::new(),
            sys_pending: VecDeque::new(),
        };
        if let Some(id) = mic {
            let (tx, rx) = mpsc::channel();
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let thread_stop = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                audio_thread(Source::Microphone, id, thread_stop, tx, ready_tx)
            });
            set.mic_rx = Some(rx);
            set.handles.push(handle);
            if let Err(error) = wait_audio_ready(ready_rx) {
                return Err(format!("audio: microphone: {error}"));
            }
        }
        if let Some(id) = audio {
            let (tx, rx) = mpsc::channel();
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let thread_stop = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                audio_thread(Source::SystemAudio, id, thread_stop, tx, ready_tx)
            });
            set.sys_rx = Some(rx);
            set.handles.push(handle);
            if let Err(error) = wait_audio_ready(ready_rx) {
                return Err(format!("audio: system audio: {error}"));
            }
        }
        Ok(set)
    }

    fn mix_frames(&mut self, frames: usize) -> Vec<i16> {
        drain_channel(&mut self.mic_rx, &mut self.mic_pending);
        drain_channel(&mut self.sys_rx, &mut self.sys_pending);
        let samples = frames * CHANNELS;
        let mut out = Vec::with_capacity(samples);
        for _ in 0..samples {
            let mic = self.mic_pending.pop_front().unwrap_or(0) as i32;
            let sys = self.sys_pending.pop_front().unwrap_or(0) as i32;
            out.push((mic + sys).clamp(i16::MIN as i32, i16::MAX as i32) as i16);
        }
        out
    }
}

impl Drop for AudioSet {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.mic_rx.take();
        self.sys_rx.take();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn drain_channel(rx: &mut Option<Receiver<Vec<i16>>>, pending: &mut VecDeque<i16>) {
    if let Some(rx) = rx {
        while let Ok(chunk) = rx.try_recv() {
            pending.extend(chunk);
        }
    }
}

fn wait_audio_ready(rx: Receiver<Result<(), String>>) -> Result<(), String> {
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("capture thread did not start".into()),
    }
}

fn audio_thread(
    source: Source,
    device_id: String,
    stop: Arc<AtomicBool>,
    tx: Sender<Vec<i16>>,
    ready: SyncSender<Result<(), String>>,
) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut capture = match audio::open_capture(source, &device_id) {
        Ok(capture) => capture,
        Err(error) => {
            let _ = ready.send(Err(error));
            if initialized {
                unsafe { CoUninitialize() };
            }
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        capture.stop();
        drop(capture);
        if initialized {
            unsafe { CoUninitialize() };
        }
        return;
    }
    let mut buffer = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        buffer.clear();
        match capture.read(&mut buffer) {
            Ok(()) => {
                if !buffer.is_empty() && tx.send(std::mem::take(&mut buffer)).is_err() {
                    break;
                }
            }
            Err(error) => {
                crate::controller::trace(&format!("record: audio read failed: {error}"));
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    capture.stop();
    drop(capture);
    if initialized {
        unsafe { CoUninitialize() };
    }
}

// ---------------------------------------------------------------------------
// Capture + encode worker
// ---------------------------------------------------------------------------

fn worker(
    path: PathBuf,
    hmon: isize,
    include_cursor: bool,
    audio_cfg: AudioConfig,
    stop: Arc<AtomicBool>,
) -> Result<RecInfo, String> {
    let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mf_started = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.is_ok();
    if !mf_started {
        if com_initialized {
            unsafe { CoUninitialize() };
        }
        return Err("Media Foundation could not start".into());
    }
    let result = run_recording(&path, hmon, include_cursor, &audio_cfg, &stop);
    unsafe {
        let _ = MFShutdown();
    }
    if com_initialized {
        unsafe { CoUninitialize() };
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
    audio_cfg: &AudioConfig,
    stop: &Arc<AtomicBool>,
) -> Result<RecInfo, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let hmon = windows::Win32::Graphics::Gdi::HMONITOR(hmon as *mut core::ffi::c_void);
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

    let with_audio = audio_cfg.mic || audio_cfg.audio;
    let mut audio = if with_audio {
        Some(AudioSet::start(
            audio_cfg.mic.then(|| audio_cfg.mic_device.clone()),
            audio_cfg.audio.then(|| audio_cfg.audio_device.clone()),
        )?)
    } else {
        None
    };

    let mut sink = MfSink::new(path, width, height, with_audio).map_err(|error| {
        crate::controller::trace(&format!("record: writer setup failed: {error}"));
        error
    })?;

    let start = Instant::now();
    sink.write_frame(&bgra, 0).map_err(|e| {
        crate::controller::trace(&format!("record: first write failed: {e}"));
        e
    })?;
    if let Some(set) = audio.as_mut() {
        let pcm = set.mix_frames(AUDIO_FRAMES_PER_VIDEO_FRAME);
        sink.write_audio(&pcm)?;
    }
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
        if let Some(set) = audio.as_mut() {
            let pcm = set.mix_frames(AUDIO_FRAMES_PER_VIDEO_FRAME);
            sink.write_audio(&pcm)?;
        }
        frame_index += 1;
    }

    sink.finalize().map_err(|e| {
        crate::controller::trace(&format!("record: finalize failed: {e}"));
        e
    })?;
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    // Whole seconds elapsed, at least 1 so the history line never says 00:00.
    let duration_secs = ((frame_index as u64 * FRAME_NS) / 1_000_000_000).max(1) as u32;
    Ok(RecInfo {
        width,
        height,
        duration_secs,
        size_bytes,
    })
}

struct AudioStream {
    index: u32,
    sample: IMFSample,
    buffer: IMFMediaBuffer,
    frames_written: u64,
}

/// A minimal H.264 (+ optional AAC) MP4 writer based on IMFSinkWriter.
struct MfSink {
    writer: IMFSinkWriter,
    sample: IMFSample,
    buffer: IMFMediaBuffer,
    stream_index: u32,
    width: u32,
    height: u32,
    audio: Option<AudioStream>,
}

impl MfSink {
    fn new(
        path: &std::path::Path,
        width: u32,
        height: u32,
        with_audio: bool,
    ) -> Result<Self, String> {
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
                .SetUINT64(&MF_MT_FRAME_RATE, (FPS << 32) | 1)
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

            let mut audio = None;
            if with_audio {
                let out_audio = MFCreateMediaType().map_err(|e| format!("audio output: {e:?}"))?;
                out_audio
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| format!("audio major: {e:?}"))?;
                out_audio
                    .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)
                    .map_err(|e| format!("audio codec: {e:?}"))?;
                out_audio
                    .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)
                    .map_err(|e| format!("audio channels: {e:?}"))?;
                out_audio
                    .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)
                    .map_err(|e| format!("audio rate: {e:?}"))?;
                out_audio
                    .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(|e| format!("audio bits: {e:?}"))?;
                out_audio
                    .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)
                    .map_err(|e| format!("audio bytes: {e:?}"))?;
                let audio_index = writer
                    .AddStream(&out_audio)
                    .map_err(|e| format!("add audio stream: {e:?}"))?;

                let in_audio = MFCreateMediaType().map_err(|e| format!("audio input: {e:?}"))?;
                in_audio
                    .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
                    .map_err(|e| format!("audio input major: {e:?}"))?;
                in_audio
                    .SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
                    .map_err(|e| format!("audio input codec: {e:?}"))?;
                in_audio
                    .SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)
                    .map_err(|e| format!("audio input channels: {e:?}"))?;
                in_audio
                    .SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)
                    .map_err(|e| format!("audio input rate: {e:?}"))?;
                in_audio
                    .SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)
                    .map_err(|e| format!("audio input bits: {e:?}"))?;
                in_audio
                    .SetUINT32(
                        &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                        SAMPLE_RATE * CHANNELS as u32 * 2,
                    )
                    .map_err(|e| format!("audio input bytes: {e:?}"))?;
                in_audio
                    .SetUINT32(
                        &MF_MT_AUDIO_BLOCK_ALIGNMENT,
                        (CHANNELS * 2) as u32,
                    )
                    .map_err(|e| format!("audio input alignment: {e:?}"))?;
                writer
                    .SetInputMediaType(audio_index, &in_audio, None::<&IMFAttributes>)
                    .map_err(|e| format!("audio input media type: {e:?}"))?;

                let audio_sample = MFCreateSample().map_err(|e| format!("audio sample: {e:?}"))?;
                let audio_buffer = MFCreateMemoryBuffer(
                    (AUDIO_FRAMES_PER_VIDEO_FRAME * CHANNELS * 2) as u32,
                )
                .map_err(|e| format!("audio buffer: {e:?}"))?;
                audio_sample
                    .AddBuffer(&audio_buffer)
                    .map_err(|e| format!("audio add buffer: {e:?}"))?;
                audio = Some(AudioStream {
                    index: audio_index,
                    sample: audio_sample,
                    buffer: audio_buffer,
                    frames_written: 0,
                });
            }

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
                .SetUINT64(&MF_MT_FRAME_RATE, (FPS << 32) | 1)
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
                audio,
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

    fn write_audio(&mut self, pcm: &[i16]) -> Result<(), String> {
        let Some(audio) = self.audio.as_mut() else {
            return Ok(());
        };
        let frames = (pcm.len() / CHANNELS) as u64;
        if frames == 0 {
            return Ok(());
        }
        let bytes = pcm.len() * 2;
        let ts = (audio.frames_written as i128 * 10_000_000 / SAMPLE_RATE as i128) as i64;
        let next =
            ((audio.frames_written + frames) as i128 * 10_000_000 / SAMPLE_RATE as i128) as i64;
        unsafe {
            let mut data: *mut u8 = std::ptr::null_mut();
            audio
                .buffer
                .Lock(&mut data, None, None)
                .map_err(|e| format!("audio lock: {e:?}"))?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, data, bytes);
            audio
                .buffer
                .Unlock()
                .map_err(|e| format!("audio unlock: {e:?}"))?;
            audio
                .buffer
                .SetCurrentLength(bytes as u32)
                .map_err(|e| format!("audio length: {e:?}"))?;
            audio
                .sample
                .SetSampleTime(ts)
                .map_err(|e| format!("audio time: {e:?}"))?;
            audio
                .sample
                .SetSampleDuration(next - ts)
                .map_err(|e| format!("audio duration: {e:?}"))?;
            self.writer
                .WriteSample(audio.index, &audio.sample)
                .map_err(|e| format!("write audio: {e:?}"))?;
        }
        audio.frames_written += frames;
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
