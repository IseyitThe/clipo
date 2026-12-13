//! Tray flyout panel: a borderless Win32 window painted with Direct2D.
//!
//! Painting is immediate-mode. Each frame we walk the layout from the top,
//! draw it, and record hit rectangles so clicks can be resolved afterwards.

mod render;

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

use crate::i18n::t;
use crate::state;
use crate::theme::{self, Palette};
use render::{Font, Rect, Renderer};

pub const PANEL_W: f32 = 380.0;
pub const PANEL_H: f32 = 560.0;

const CLASS: windows::core::PCWSTR = w!("clipo.panel");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    CaptureArea,
    CaptureFullscreen,
    Record,
    Settings,
    Close,
}

pub struct Panel {
    hwnd: HWND,
    renderer: Renderer,
    scale: f32,
    visible: bool,
    hover: Option<Hit>,
    hits: Vec<(Hit, Rect)>,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

pub fn toggle() {
    let visible = PANEL.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = unsafe { Panel::create().ok() };
        }
        slot.as_ref().map(|p| p.visible).unwrap_or(false)
    });

    // Never call into Win32 while the panel cell is borrowed: those calls can
    // dispatch window messages straight back into this module.
    if visible {
        hide();
    } else {
        show();
    }
}

pub fn show() {
    let Some((hwnd, width, height)) = PANEL.with(|cell| {
        cell.borrow().as_ref().map(|p| {
            (
                p.hwnd,
                (PANEL_W * p.scale).round() as i32,
                (PANEL_H * p.scale).round() as i32,
            )
        })
    }) else {
        return;
    };

    let (x, y) = anchor_position(width, height);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
    }

    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.visible = true;
        }
    });

    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn hide() {
    let Some(hwnd) = PANEL.with(|cell| cell.borrow().as_ref().map(|p| p.hwnd)) else {
        return;
    };

    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }

    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.visible = false;
            panel.hover = None;
        }
    });
}

pub fn is_visible() -> bool {
    PANEL.with(|cell| cell.borrow().as_ref().is_some_and(|p| p.visible))
}

impl Panel {
    unsafe fn create() -> Result<Self> {
        let hinstance = unsafe { GetModuleHandleW(None)? };

        static REGISTERED: std::sync::Once = std::sync::Once::new();
        REGISTERED.call_once(|| unsafe {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&wc);
        });

        let scale = primary_scale();
        let width = (PANEL_W * scale).round() as i32;
        let height = (PANEL_H * scale).round() as i32;
        let (x, y) = anchor_position(width, height);

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                &HSTRING::from("clipo"),
                WS_POPUP | WS_THICKFRAME,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
        let scale = if dpi > 0.0 { dpi / 96.0 } else { scale };

        let renderer = unsafe { Renderer::new(hwnd)? };
        renderer.set_dpi(scale * 96.0);

        unsafe {
            apply_chrome(hwnd);
        }

        Ok(Self {
            hwnd,
            renderer,
            scale,
            visible: false,
            hover: None,
            hits: Vec::new(),
        })
    }

    fn phys_width(&self) -> i32 {
        (PANEL_W * self.scale).round() as i32
    }

    fn phys_height(&self) -> i32 {
        (PANEL_H * self.scale).round() as i32
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(hit, _)| *hit)
    }

    fn paint(&mut self) {
        let palette = palette();
        self.hits.clear();

        self.renderer.begin();
        self.renderer.clear(palette.bg);
        self.draw_home(palette);
        self.renderer.end();
    }

    fn draw_home(&mut self, p: Palette) {
        let root = Rect::new(0.0, 0.0, PANEL_W, PANEL_H);

        // Header -------------------------------------------------------------
        self.renderer.text(
            "clipo",
            Font::new("Segoe UI Variable Display", 21.0).bold(),
            root.at(20.0, 18.0, 200.0, 28.0),
            p.text,
        );
        self.renderer.text(
            &t("app.tagline"),
            Font::new("Segoe UI Variable Text", 11.5),
            root.at(21.0, 44.0, 220.0, 18.0),
            p.text_faint,
        );

        let close = root.at(PANEL_W - 20.0 - 28.0, 18.0, 28.0, 28.0);
        if self.hover == Some(Hit::Close) {
            self.renderer.fill_round(close, 8.0, p.surface);
        }
        self.renderer.text(
            "✕",
            Font::new("Segoe UI Symbol", 13.0),
            close.at(8.0, 4.0, 20.0, 20.0),
            p.text_muted,
        );
        self.hits.push((Hit::Close, close));

        // Primary capture card -----------------------------------------------
        let card = root.at(16.0, 80.0, PANEL_W - 32.0, 88.0);
        let card_bg = if self.hover == Some(Hit::CaptureArea) {
            p.surface_hover
        } else {
            p.surface
        };
        self.renderer.fill_round(card, 14.0, card_bg);
        self.renderer
            .stroke_round(card.inset(0.5), 14.0, 1.0, p.border);

        let icon = card.at(16.0, 20.0, 46.0, 46.0);
        self.renderer.fill_round(icon, 12.0, p.accent);
        draw_crop_icon(&mut self.renderer, icon.at(13.0, 13.0, 20.0, 20.0), p.on_accent);

        self.renderer.text(
            &t("panel.capture"),
            Font::new("Segoe UI Variable Text", 14.0).bold(),
            card.at(78.0, 20.0, 240.0, 20.0),
            p.text,
        );
        self.renderer.text(
            &t("panel.capture_hint"),
            Font::new("Segoe UI Variable Text", 11.5),
            card.at(78.0, 42.0, 200.0, 30.0),
            p.text_muted,
        );

        let key = card.at(card.width() - 66.0, 22.0, 50.0, 24.0);
        self.renderer.fill_round(key, 7.0, p.surface_active);
        self.renderer.text(
            &hotkey_label("capture_area"),
            Font::new("Segoe UI Variable Text", 10.5),
            key.at(0.0, 5.0, 50.0, 16.0),
            p.text_muted,
        );
        // Centre the key label: cheap trick, text is measured once per paint.
        self.hits.push((Hit::CaptureArea, card));

        // Secondary cards ----------------------------------------------------
        let half = (PANEL_W - 32.0 - 12.0) / 2.0;
        let y = 184.0;

        let record = root.at(16.0, y, half, 74.0);
        let record_bg = if self.hover == Some(Hit::Record) {
            p.surface_hover
        } else {
            p.surface
        };
        self.renderer.fill_round(record, 14.0, record_bg);
        self.renderer
            .stroke_round(record.inset(0.5), 14.0, 1.0, p.border);
        self.renderer.text(
            &t("panel.record"),
            Font::new("Segoe UI Variable Text", 13.0).bold(),
            record.at(16.0, 16.0, half - 32.0, 20.0),
            p.text,
        );
        self.renderer.text(
            &t("panel.record_hint"),
            Font::new("Segoe UI Variable Text", 10.5),
            record.at(16.0, 38.0, half - 32.0, 28.0),
            p.text_faint,
        );
        self.hits.push((Hit::Record, record));

        let full = root.at(16.0 + half + 12.0, y, half, 74.0);
        let full_bg = if self.hover == Some(Hit::CaptureFullscreen) {
            p.surface_hover
        } else {
            p.surface
        };
        self.renderer.fill_round(full, 14.0, full_bg);
        self.renderer
            .stroke_round(full.inset(0.5), 14.0, 1.0, p.border);
        self.renderer.text(
            &t("panel.fullscreen"),
            Font::new("Segoe UI Variable Text", 13.0).bold(),
            full.at(16.0, 16.0, half - 32.0, 20.0),
            p.text,
        );
        self.renderer.text(
            &t("panel.fullscreen_hint"),
            Font::new("Segoe UI Variable Text", 10.5),
            full.at(16.0, 38.0, half - 32.0, 28.0),
            p.text_faint,
        );
        self.hits.push((Hit::CaptureFullscreen, full));

        // Recent -------------------------------------------------------------
        self.renderer.text(
            &t("panel.recent"),
            Font::new("Segoe UI Variable Text", 11.5).bold(),
            root.at(20.0, 282.0, 200.0, 18.0),
            p.text_faint,
        );

        let has_history = state::with(|s| !s.history.is_empty());
        if has_history {
            self.draw_history(p, root);
        } else {
            let empty = root.at(16.0, 306.0, PANEL_W - 32.0, 150.0);
            self.renderer.fill_round(empty, 14.0, p.surface);
            self.renderer
                .stroke_round(empty.inset(0.5), 14.0, 1.0, p.border);
            let title = t("panel.empty");
            let title_font = Font::new("Segoe UI Variable Text", 12.5).bold();
            let (title_w, _) = self.renderer.measure(&title, &title_font, 400.0);
            self.renderer.text(
                &title,
                title_font,
                Rect::new(empty.left + (empty.width() - title_w) / 2.0, empty.top + 52.0, 320.0, 20.0),
                p.text_muted,
            );

            let hint = t("panel.empty_hint").replace("{hotkey}", &hotkey_label("capture_area"));
            let hint_font = Font::new("Segoe UI Variable Text", 11.0);
            let (hint_w, _) = self.renderer.measure(&hint, &hint_font, 400.0);
            self.renderer.text(
                &hint,
                hint_font,
                Rect::new(empty.left + (empty.width() - hint_w) / 2.0, empty.top + 74.0, 320.0, 20.0),
                p.text_faint,
            );
        }

        // Footer -------------------------------------------------------------
        let settings = root.at(PANEL_W - 20.0 - 28.0, PANEL_H - 44.0, 28.0, 28.0);
        if self.hover == Some(Hit::Settings) {
            self.renderer.fill_round(settings, 8.0, p.surface);
        }
        self.renderer.text(
            "⚙",
            Font::new("Segoe UI Symbol", 14.0),
            settings.at(6.0, 4.0, 20.0, 20.0),
            p.text_muted,
        );
        self.hits.push((Hit::Settings, settings));
    }

    fn draw_history(&mut self, p: Palette, root: Rect) {
        let items: Vec<(String, u32, u32)> = state::with(|s| {
            s.history
                .iter()
                .take(3)
                .map(|e| (e.path.clone(), e.width, e.height))
                .collect()
        });

        let mut y = 306.0;
        for (i, (path, w, h)) in items.iter().enumerate() {
            let row = root.at(16.0, y, PANEL_W - 32.0, 62.0);
            self.renderer.fill_round(row, 12.0, p.surface);
            self.renderer
                .stroke_round(row.inset(0.5), 12.0, 1.0, p.border);

            let thumb = row.at(8.0, 8.0, 82.0, 46.0);
            self.renderer.fill_round(thumb, 8.0, p.surface_active);

            let name = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            self.renderer.text(
                &name,
                Font::new("Segoe UI Variable Text", 12.0),
                row.at(100.0, 14.0, row.width() - 120.0, 18.0),
                p.text,
            );
            self.renderer.text(
                &format!("{w} × {h}"),
                Font::new("Segoe UI Variable Text", 10.5),
                row.at(100.0, 34.0, row.width() - 120.0, 16.0),
                p.text_faint,
            );
            let _ = i;
            y += 70.0;
        }
    }
}

fn draw_crop_icon(r: &mut Renderer, box_: Rect, color: theme::Rgba) {
    let t = 1.8;
    let arm = 7.0;
    // Four brackets.
    r.fill(Rect::new(box_.left, box_.top, arm, t), color);
    r.fill(Rect::new(box_.left, box_.top, t, arm), color);
    r.fill(Rect::new(box_.right - arm, box_.top, arm, t), color);
    r.fill(Rect::new(box_.right - t, box_.top, t, arm), color);
    r.fill(Rect::new(box_.left, box_.bottom - t, arm, t), color);
    r.fill(Rect::new(box_.left, box_.bottom - arm, t, arm), color);
    r.fill(Rect::new(box_.right - arm, box_.bottom - t, arm, t), color);
    r.fill(Rect::new(box_.right - t, box_.bottom - arm, t, arm), color);
    // Centre dot.
    r.fill_round(box_.at(7.5, 7.5, 5.0, 5.0), 2.5, color);
}

fn hotkey_label(which: &str) -> String {
    state::with(|s| {
        let spec = match which {
            "capture_fullscreen" => &s.settings.hotkeys.capture_fullscreen,
            _ => &s.settings.hotkeys.capture_area,
        };
        if spec.trim().is_empty() {
            t("settings.hotkeys.none")
        } else {
            spec.clone()
        }
    })
}

pub fn palette() -> Palette {
    let mode = state::with(|s| s.settings.theme);
    match mode {
        crate::storage::ThemeMode::Light => theme::LIGHT,
        crate::storage::ThemeMode::Dark => theme::DARK,
        crate::storage::ThemeMode::System => {
            if system_light() {
                theme::LIGHT
            } else {
                theme::DARK
            }
        }
    }
}

fn system_light() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let path = windows::core::HSTRING::from(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
    );
    let name = windows::core::HSTRING::from("AppsUseLightTheme");
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path,
            &name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut _ as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_ok() && value != 0
}

fn primary_scale() -> f32 {
    crate::monitor::primary()
        .map(|m| m.scale())
        .unwrap_or(1.0)
}

fn anchor_position(width: i32, height: i32) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut work = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut _ as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    let margin = 12;
    (
        work.right - width - margin,
        work.bottom - height - margin,
    )
}

unsafe fn apply_chrome(hwnd: HWND) {
    unsafe {
        let dark = windows::core::BOOL::from(!palette().is_dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        );
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                PANEL.with(|cell| {
                    if let Some(panel) = cell.borrow_mut().as_mut() {
                        panel.paint();
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let scale = PANEL.with(|c| c.borrow().as_ref().map(|p| p.scale).unwrap_or(1.0));
                let hit = PANEL.with(|c| {
                    c.borrow()
                        .as_ref()
                        .and_then(|p| p.hit_at(x / scale, y / scale))
                });
                let changed = PANEL.with(|c| {
                    let mut guard = c.borrow_mut();
                    match guard.as_mut() {
                        Some(panel) if panel.hover != hit => {
                            panel.hover = hit;
                            true
                        }
                        _ => false,
                    }
                });
                if changed {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let (hit, controller) = PANEL.with(|c| {
                    let guard = c.borrow();
                    let panel = guard.as_ref();
                    let hit = panel.and_then(|p| p.hit_at(x / p.scale, y / p.scale));
                    (hit, state::with(|s| s.controller))
                });
                match hit {
                    Some(Hit::CaptureArea) => {
                        hide();
                        crate::app::Command::CaptureArea.post(controller);
                    }
                    Some(Hit::CaptureFullscreen) => {
                        hide();
                        crate::app::Command::CaptureFullscreen.post(controller);
                    }
                    Some(Hit::Close) => hide(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 == 0x1B => {
                hide();
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let inactive = (wparam.0 & 0xFFFF) == 0;
                if inactive {
                    let close_on_blur =
                        state::with(|s| s.settings.close_panel_on_focus_loss);
                    if close_on_blur {
                        hide();
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
