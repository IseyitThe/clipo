//! The frozen-screen area selector.
//!
//! One borderless window per monitor, each showing its own captured frame,
//! darkened. Dragging cuts a bright hole in the dim layer. Everything is drawn
//! with GDI from pre-captured bitmaps, so the whole thing appears instantly and
//! the desktop never repaints underneath.

mod gdi;

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, HDC, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

use crate::capture::{self, Frame};
use crate::monitor::{self, Monitor, RectI};
use crate::{i18n, state};

const CLASS: PCWSTR = w!("clipo.overlay");

const ACCENT: u32 = 0x00FF8B6E; // matches the panel accent, 0x00BBGGRR
const HINT_BG: u32 = 0x00_1A_1A_1F;
const TEXT: u32 = 0x00F2F2F5;

struct OverlayWin {
    hwnd: HWND,
    origin: (i32, i32),
    size: (i32, i32),
    dim: gdi::Surface,
    bright: gdi::Surface,
    /// Offscreen frame: everything is drawn here, then blitted in one go.
    back: gdi::Surface,
}

struct Session {
    windows: Vec<OverlayWin>,
    monitors: Vec<Monitor>,
    frames: Vec<Frame>,
    /// Pointer state in virtual-desktop coordinates.
    anchor: Option<(i32, i32)>,
    cursor: (i32, i32),
    dragging: bool,
    done: bool,
    result: Option<RectI>,
    /// Top-level window rectangles, sampled before the overlays appeared.
    window_rects: Vec<RectI>,
    hint_monitor: usize,
    hint_font: gdi::Text,
    pill_font: gdi::Text,
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

impl Session {
    fn selection(&self) -> Option<RectI> {
        let (ax, ay) = self.anchor?;
        let (cx, cy) = self.cursor;
        let x = ax.min(cx);
        let y = ay.min(cy);
        Some(RectI::new(x, y, (ax - cx).abs(), (ay - cy).abs()))
    }
}

/// Show the selector and return the chosen pixels.
pub fn select_area() -> Option<Frame> {
    let monitors = monitor::enumerate();
    if monitors.is_empty() {
        return None;
    }
    let include_cursor = state::with(|s| s.settings.include_cursor);

    // Capture every monitor before any overlay exists.
    let mut frames = Vec::with_capacity(monitors.len());
    for m in &monitors {
        frames.push(capture::capture_monitor(m, include_cursor).ok()?);
    }

    let window_rects = top_level_rects();

    let hinstance = unsafe { GetModuleHandleW(None).ok()? };
    register_class(hinstance);

    let mut windows = Vec::with_capacity(monitors.len());
    for (i, m) in monitors.iter().enumerate() {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("clipo"),
                WS_POPUP,
                m.rect.x,
                m.rect.y,
                m.rect.w,
                m.rect.h,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .ok()?
        };
        let dim = gdi::Surface::from_frame(&frames[i], Some(0.45))?;
        let bright = gdi::Surface::from_frame(&frames[i], None)?;
        let back = gdi::Surface::blank(m.rect.w, m.rect.h)?;
        windows.push(OverlayWin {
            hwnd,
            origin: (m.rect.x, m.rect.y),
            size: (m.rect.w, m.rect.h),
            dim,
            bright,
            back,
        });
    }

    let (cx, cy) = cursor_pos();
    let hint_monitor = monitors
        .iter()
        .position(|m| m.rect.contains(cx, cy))
        .unwrap_or(0);

    SESSION.with(|cell| {
        *cell.borrow_mut() = Some(Session {
            windows,
            monitors: monitors.clone(),
            frames,
            anchor: None,
            cursor: (cx, cy),
            dragging: false,
            done: false,
            result: None,
            window_rects,
            hint_monitor,
            hint_font: gdi::Text::new(14, false).unwrap(),
            pill_font: gdi::Text::new(13, true).unwrap(),
        });
    });

    // Show everything, then run a nested loop until a choice is made.
    let handles: Vec<HWND> = SESSION.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.windows.iter().map(|w| w.hwnd).collect())
            .unwrap_or_default()
    });

    for hwnd in &handles {
        unsafe {
            let _ = ShowWindow(*hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                *hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(Some(*hwnd), None, false);
        }
    }

    if let Some(hwnd) = handles.get(hint_monitor).or(handles.first()) {
        unsafe {
            let _ = SetForegroundWindow(*hwnd);
        }
    }

    let mut msg = MSG::default();
    loop {
        let alive = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !alive.as_bool() {
            break;
        }
        let done = SESSION.with(|cell| {
            cell.borrow().as_ref().is_none_or(|s| s.done)
        });
        if done {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Tear down windows first, then release the bitmaps.
    let session = SESSION.with(|cell| cell.borrow_mut().take());
    for hwnd in &handles {
        unsafe {
            let _ = DestroyWindow(*hwnd);
        }
    }

    let session = session?;
    let rect = session.result?;
    capture::stitch(&rect, &session.monitors, &session.frames)
}

fn register_class(hinstance: HMODULE) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn invalidate_all() {
    SESSION.with(|cell| {
        if let Some(session) = cell.borrow().as_ref() {
            for win in &session.windows {
                unsafe {
                    let _ = InvalidateRect(Some(win.hwnd), None, false);
                }
            }
        }
    });
}

fn finish(rect: Option<RectI>) {
    SESSION.with(|cell| {
        if let Some(session) = cell.borrow_mut().as_mut() {
            session.result = rect;
            session.done = true;
            // Wake the modal loop: it only re-checks `done` when a message
            // arrives, and the last thing the user did may be the last one.
            for win in &session.windows {
                unsafe {
                    let _ = PostMessageW(Some(win.hwnd), WM_APP + 42, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

fn virtual_point(win_hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let local_x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let local_y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    let origin = SESSION.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.windows.iter().find(|w| w.hwnd == win_hwnd))
            .map(|w| w.origin)
            .unwrap_or((0, 0))
    });
    (origin.0 + local_x, origin.1 + local_y)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                paint(hwnd, dc);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = virtual_point(hwnd, lparam);
                let changed = SESSION.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    match guard.as_mut() {
                        Some(session) if session.cursor != (x, y) => {
                            session.cursor = (x, y);
                            true
                        }
                        _ => false,
                    }
                });
                if changed {
                    invalidate_all();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = virtual_point(hwnd, lparam);
                SESSION.with(|cell| {
                    if let Some(session) = cell.borrow_mut().as_mut() {
                        session.anchor = Some((x, y));
                        session.cursor = (x, y);
                        session.dragging = true;
                    }
                });
                invalidate_all();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = virtual_point(hwnd, lparam);
                let rect = SESSION.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(session) = guard.as_mut() else {
                        return None;
                    };
                    session.cursor = (x, y);
                    session.dragging = false;
                    let selection = session.selection();
                    selection.filter(|r| r.w >= 4 && r.h >= 4).or_else(|| {
                        // A click picks the window under the pointer.
                        session
                            .window_rects
                            .iter()
                            .find(|r| r.contains(x, y))
                            .map(|r| clip_to_monitors(r, &session.monitors, x, y))
                            .filter(|r| r.w >= 4 && r.h >= 4)
                    })
                });
                finish(rect);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = virtual_point(hwnd, lparam);
                let rect = SESSION.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .and_then(|s| s.monitors.iter().find(|m| m.rect.contains(x, y)))
                        .map(|m| m.rect)
                });
                finish(rect);
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 == 0x1B => {
                finish(None);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let _ = SetCursor(Some(LoadCursorW(None, IDC_CROSS).unwrap_or_default()));
                LRESULT(1)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Keep a picked window inside the monitor the pointer is on.
fn clip_to_monitors(rect: &RectI, monitors: &[Monitor], x: i32, y: i32) -> RectI {
    let host = monitors
        .iter()
        .find(|m| m.rect.contains(x, y))
        .map(|m| m.rect)
        .unwrap_or(*rect);
    let left = rect.x.max(host.x).max(0);
    let top = rect.y.max(host.y).max(0);
    let right = rect.right().min(host.right());
    let bottom = rect.bottom().min(host.bottom());
    RectI::new(left, top, (right - left).max(1), (bottom - top).max(1))
}

fn paint(hwnd: HWND, ps_dc: HDC) {
    SESSION.with(|cell| {
        let guard = cell.borrow();
        let Some(session) = guard.as_ref() else {
            return;
        };
        let Some(win) = session.windows.iter().find(|w| w.hwnd == hwnd) else {
            return;
        };

        let (w, h) = win.size;
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };

        // Draw into the back buffer, then present it with a single blit.
        let dc = win.back.hdc;

        // Frozen, darkened desktop.
        gdi::blit(dc, &win.dim, full, 0, 0, w, h);

        // The bright cut-out plus its frame.
        let local = |r: &RectI| RectI {
            x: r.x - win.origin.0,
            y: r.y - win.origin.1,
            w: r.w,
            h: r.h,
        };

        if let Some(selection) = session.selection().filter(|r| r.w > 0 && r.h > 0) {
            let lr = local(&selection);
            let ix = lr.x.max(0);
            let iy = lr.y.max(0);
            let iw = (lr.right().min(w) - ix).max(0);
            let ih = (lr.bottom().min(h) - iy).max(0);
            if iw > 0 && ih > 0 {
                let src = RECT {
                    left: ix,
                    top: iy,
                    right: ix + iw,
                    bottom: iy + ih,
                };
                gdi::blit(dc, &win.bright, src, ix, iy, iw, ih);
            }
            // Edges.
            let border = 1;
            gdi::fill(dc, RECT { left: lr.x, top: lr.y, right: lr.right(), bottom: lr.y + border }, ACCENT);
            gdi::fill(dc, RECT { left: lr.x, top: lr.bottom() - border, right: lr.right(), bottom: lr.bottom() }, ACCENT);
            gdi::fill(dc, RECT { left: lr.x, top: lr.y, right: lr.x + border, bottom: lr.bottom() }, ACCENT);
            gdi::fill(dc, RECT { left: lr.right() - border, top: lr.y, right: lr.right(), bottom: lr.bottom() }, ACCENT);

            // Size pill above the selection, or inside when there is no room.
            let label = format!("{} × {}", selection.w, selection.h);
            let pill_w = 12 + label.len() as i32 * 8;
            let pill_h = 26;
            let pill_x = lr.x.max(4);
            let pill_y = if lr.y >= pill_h + 8 {
                lr.y - pill_h - 8
            } else {
                lr.y + 8
            };
            if pill_y >= 0 && pill_x + pill_w <= w {
                let pill = RECT {
                    left: pill_x,
                    top: pill_y,
                    right: pill_x + pill_w,
                    bottom: pill_y + pill_h,
                };
                win.back.fill_round_aa(pill, ACCENT, pill_h as f32 / 2.0);
                session.pill_font.draw(
                    dc,
                    &label,
                    RECT { left: pill_x, top: pill_y, ..pill },
                    0x00_14_1A_22,
                    true,
                );
            }
        }

        // Window hover preview when not dragging.
        if !session.dragging && session.anchor.is_none() {
            if let Some(rect) = session
                .window_rects
                .iter()
                .find(|r| r.contains(session.cursor.0, session.cursor.1))
            {
                let lr = local(rect);
                gdi::frame_rect(
                    dc,
                    RECT {
                        left: lr.x,
                        top: lr.y,
                        right: lr.right(),
                        bottom: lr.bottom(),
                    },
                    0x00FF_FFFF,
                    1,
                );
            }
        }

        // Instructions, once, on the monitor under the pointer.
        if session.windows.get(session.hint_monitor).map(|w| w.hwnd) == Some(hwnd) {
            let hint = i18n::t("overlay.hint");
            let width = (hint.chars().count() as i32 * 7).max(240) + 40;
            let bar = RECT {
                left: (w - width) / 2,
                top: 28,
                right: (w + width) / 2,
                bottom: 28 + 42,
            };
            win.back.fill_round_aa(bar, HINT_BG, 12.0);
            session.hint_font.draw(dc, &hint, bar, TEXT, true);
        }

        // One blit to the window: no partial frames, no flicker.
        gdi::blit(ps_dc, &win.back, full, 0, 0, w, h);
    });
}

fn top_level_rects() -> Vec<RectI> {
    let mut list: Vec<RectI> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_window), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let list = &mut *(lparam.0 as *mut Vec<RectI>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return TRUE;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return TRUE;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            let r = RectI::from_win32(rect);
            if r.w > 2 && r.h > 2 {
                list.push(r);
            }
        }
        TRUE
    }
}
