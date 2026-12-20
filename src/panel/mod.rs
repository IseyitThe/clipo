//! Tray flyout: borderless Win32 window painted with Direct2D.
//!
//! Two pages share one window: a home view with quick actions and recent
//! captures, and a settings view. Painting is immediate-mode; clicks are
//! resolved afterwards from the hit rectangles recorded while painting.
//!
//! Rule of thumb: never call Win32 from inside a `PANEL.with` borrow. Those
//! calls can dispatch messages straight back into this file, and a re-entrant
//! `borrow_mut` is a panic.

pub(crate) mod render;
pub(crate) mod ui;

use std::cell::RefCell;
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::app::Command;
use crate::storage::{BlurStyle, ImageFormat, Settings, ThemeMode};
use crate::{autostart, dialogs, files, hotkeys, i18n, state, storage, theme};
use render::{Font, Rect, Renderer};
use ui::{DISPLAY_FAMILY, TEXT_FAMILY, Ui};

pub const PANEL_W: f32 = 380.0;
pub const PANEL_H: f32 = 600.0;
/// Corner radius of the window outline, in DIPs.
const RADIUS: f32 = 16.0;
/// Height of the wordmark in the header, in DIPs.
const LOGO_HEIGHT: f32 = 21.0;
/// The wordmark itself, baked into the binary.
const LOGO: &[u8] = include_bytes!("../../assets/logo.png");

/// Never let the panel take more than the work area minus a margin.
fn panel_height(scale: f32) -> f32 {
    let work = crate::monitor::primary()
        .map(|m| m.work)
        .unwrap_or(crate::monitor::RectI::new(0, 0, 1920, 1080));
    let available = (work.h as f32 - 24.0 * scale) / scale;
    PANEL_H.min(available).max(320.0)
}

const CLASS: PCWSTR = w!("clipo.panel");
const TIMER_ANIM: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Home,
    Welcome,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Confirm {
    Settings,
    Hotkeys,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Bind {
    Area,
    Fullscreen,
    Panel,
    Record,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    CaptureArea,
    CaptureFullscreen,
    Record,
    Settings,
    Help,
    StarGithub,
    Home,
    WelcomeDone,
    LangEn,
    LangTr,
    ThemeSystem,
    ThemeDark,
    ThemeLight,
    ToggleCopy,
    ToggleSave,
    ToggleCursor,
    BlurPixelate,
    BlurGaussian,
    BlurFrosted,
    ToggleSound,
    SoundVolume,
    ToggleToast,
    ToggleAutostart,
    PickFolder,
    PatternShort,
    PatternLong,
    PatternPlain,
    FormatPng,
    FormatJpeg,
    JpegQuality,
    GaussianDensity,
    Recent(usize),
    RecentReveal(usize),
    BindArea,
    BindFullscreen,
    BindPanel,
    BindRecord,
    ResetHotkeys,
    ResetSettings,
    CheckUpdates,
    ConfirmOk,
    ConfirmCancel,
    HistMinus,
    HistPlus,
    ToggleAutoDelete,
    RetMinus,
    RetPlus,
}

pub struct Panel {
    hwnd: HWND,
    renderer: Renderer,
    scale: f32,
    visible: bool,
    page: Page,
    scroll: f32,
    scroll_target: f32,
    max_scroll: f32,
    hits: Vec<(Hit, Rect)>,
    thumbs: std::collections::HashMap<String, Option<ID2D1Bitmap>>,
    logo: Option<ID2D1Bitmap>,
    logo_width: f32,
    logo_dark: bool,
    hover: Option<Hit>,
    drag: Option<Hit>,
    /// The page being left, kept as a framebuffer copy so it can slide away
    /// while the new page fades up underneath. Freed when the transition ends.
    page_snapshot: Option<Vec<u8>>,
    page_t: f32,
    page_dir: f32,
    anims: ui::Anims,
    mouse: (f32, f32),
    dip_height: f32,
    open: f32,
    last_tick: Instant,
    shown_at: Instant,
    hidden_at: Instant,
    base: (i32, i32),
    /// Last position/size given to SetWindowPos, so idle animation ticks do
    /// not re-place the layered window for nothing.
    placed: (i32, i32, i32, i32),
    /// Cached (images, videos) bytes for the Home footer; cleared on repaint
    /// triggers so changes to the folder, pattern or files show up.
    saved_sizes: Option<(u64, u64)>,
    listening: Option<Bind>,
    /// A confirmation card is open for settings or key bindings reset.
    confirm: Option<Confirm>,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

pub fn toggle() {
    let visible = PANEL.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = unsafe { Panel::create().ok() };
        }
        slot.as_ref().map(|p| p.visible).unwrap_or(false)
    });
    if visible {
        hide();
    } else {
        // Clicking the tray icon while open first blurs (and hides) the panel,
        // then delivers the click. Ignore that echoed toggle.
        let just_hidden = PANEL.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|p| p.hidden_at.elapsed().as_millis() < 250)
                .unwrap_or(false)
        });
        if !just_hidden {
            show();
        }
    }
}

pub fn show() {
    let Some((hwnd, width, height, base)) = PANEL.with(|cell| {
        cell.borrow().as_ref().map(|p| {
            let width = (PANEL_W * p.scale).round() as i32;
            let height = (p.dip_height * p.scale).round() as i32;
            (p.hwnd, width, height, anchor_position(width, height))
        })
    }) else {
        return;
    };

    unsafe {
        // Start fully transparent so the flyout fades in instead of popping.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            base.0,
            base.1 + 14,
            width,
            height,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(hwnd);
    }

    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.visible = true;
            panel.open = 0.0;
            panel.shown_at = Instant::now();
            panel.base = base;
            panel.listening = None;
            panel.last_tick = Instant::now();
            panel.anims = ui::Anims::new();
            panel.confirm = None;
            panel.saved_sizes = None;
        }
    });

    fine_timer(true);
    unsafe {
        SetTimer(Some(hwnd), TIMER_ANIM, 15, None);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn open_settings() {
    let missing = PANEL.with(|cell| cell.borrow().is_none());
    if missing {
        PANEL.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = unsafe { Panel::create().ok() };
            }
        });
    }
    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.page = Page::Settings;
            panel.scroll = 0.0;
            panel.scroll_target = 0.0;
            panel.confirm = None;
        }
    });
    show();
}

pub fn open_welcome() {
    let missing = PANEL.with(|cell| cell.borrow().is_none());
    if missing {
        PANEL.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = unsafe { Panel::create().ok() };
            }
        });
    }
    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.page = Page::Welcome;
            panel.scroll = 0.0;
            panel.scroll_target = 0.0;
            panel.confirm = None;
        }
    });
    show();
}

pub fn hide() {
    let Some(hwnd) = PANEL.with(|cell| cell.borrow().as_ref().map(|p| p.hwnd)) else {
        return;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
    }
    fine_timer(false);
    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.visible = false;
            panel.hover = None;
            if panel.listening.take().is_some() {
                // Leaving mid-record must not leave global hotkeys disabled.
                Command::EnableHotkeys.post(state::with(|s| s.controller));
            }
            panel.hidden_at = Instant::now();
            // A transition cannot finish while the window is hidden, and its
            // copy would otherwise stay in memory until the next page change.
            panel.page_t = 1.0;
            panel.page_snapshot = None;
            panel.confirm = None;
        }
    });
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

        let scale = crate::monitor::primary().map(|m| m.scale()).unwrap_or(1.0);
        let dip_height = panel_height(scale);
        let width = (PANEL_W * scale).round() as i32;
        let height = (dip_height * scale).round() as i32;
        let base = anchor_position(width, height);

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                CLASS,
                &HSTRING::from("clipo"),
                WS_POPUP,
                base.0,
                base.1,
                width,
                height,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        // One source of truth for pixels: the monitor we anchor to. The shell
        // APIs disagree about DPI here, so we do not ask them again.
        let width = (PANEL_W * scale).round() as i32;
        let height = (dip_height * scale).round() as i32;
        let (x, y) = anchor_position(width, height);
        unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
        }

        let mut renderer = unsafe { Renderer::new(hwnd)? };
        renderer.set_dpi(scale * 96.0);
        renderer.resize(width as u32, height as u32);
        unsafe {
            apply_chrome(hwnd);
        }

        Ok(Self {
            hwnd,
            renderer,
            scale,
            dip_height: panel_height(scale),
            visible: false,
            page: Page::Home,
            scroll: 0.0,
            scroll_target: 0.0,
            max_scroll: 0.0,
            hits: Vec::new(),
            thumbs: std::collections::HashMap::new(),
            logo: None,
            logo_width: 0.0,
            logo_dark: false,
            hover: None,
            drag: None,
            page_snapshot: None,
            page_t: 1.0,
            page_dir: 1.0,
            anims: ui::Anims::new(),
            mouse: (-1.0, -1.0),
            open: 0.0,
            last_tick: Instant::now(),
            shown_at: Instant::now(),
            // Old enough that the very first toggle is never mistaken for the
            // echo of a blur-triggered hide.
            hidden_at: Instant::now() - std::time::Duration::from_secs(60),
            base,
            placed: (i32::MIN, i32::MIN, 0, 0),
            saved_sizes: None,
            listening: None,
            confirm: None,
        })
    }

    fn thumb(&mut self, path: &str) -> Option<ID2D1Bitmap> {
        if let Some(cached) = self.thumbs.get(path) {
            return cached.clone();
        }
        if self.thumbs.len() > 24 {
            self.thumbs.clear();
        }
        let scale = self.scale;
        let bitmap = self.renderer.load_thumb(
            path,
            (84.0 * scale).round() as u32,
            (48.0 * scale).round() as u32,
            11.0 * scale,
        );
        self.thumbs.insert(path.to_string(), bitmap.clone());
        bitmap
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

        let root = Rect::new(0.0, 0.0, PANEL_W, self.dip_height);
        let page = self.page;
        let scroll = self.scroll;
        let mouse = self.mouse;
        let listening = self.listening;

        // The wordmark is tinted per theme, so it is rebuilt when that changes.
        if self.logo.is_none() || self.logo_dark != palette.is_dark {
            let target_h = (LOGO_HEIGHT * self.scale).round() as u32;
            if let Some((bitmap, width)) = self.renderer.load_logo(LOGO, target_h, palette.text) {
                self.logo = Some(bitmap);
                self.logo_width = width as f32 / self.scale;
                self.logo_dark = palette.is_dark;
            }
        }

        self.renderer.begin();
        self.renderer.clear(crate::theme::Rgba::transparent());

        // The page on its way in slides over the page being left, which stays
        // still underneath it. One move, no double motion.
        let slide = if self.page_t < 1.0 {
            let eased = ui::ease_out(self.page_t);
            self.page_dir * (1.0 - eased) * 14.0 * self.scale
        } else {
            0.0
        };
        self.renderer.set_translate(slide);
        self.renderer.fill_round(root, RADIUS, palette.bg);
        let history: Vec<(String, u32, u32, storage::HistoryKind, Option<u32>, u64)> =
            state::with(|s| {
                s.history
                    .iter()
                    .take(3)
                    .map(|e| {
                        (
                            e.path.clone(),
                            e.width,
                            e.height,
                            e.kind,
                            e.duration_secs,
                            e.size_bytes,
                        )
                    })
                    .collect()
            });
        let thumbs: Vec<Option<ID2D1Bitmap>> = if page == Page::Home {
            history
                .iter()
                .map(|(p, _, _, _, _, _)| self.thumb(p))
                .collect()
        } else {
            Vec::new()
        };
        let saved_sizes = if page == Page::Home {
            *self
                .saved_sizes
                .get_or_insert_with(crate::retention::saved_sizes)
        } else {
            (0, 0)
        };

        let content_height = {
            let mut ui = Ui {
                r: &mut self.renderer,
                p: palette,
                hits: &mut self.hits,
                anims: &mut self.anims,
                mouse,
                clip: root,
            };
            match page {
                Page::Home => {
                    draw_home(
                        &mut ui,
                        root,
                        &history,
                        &thumbs,
                        saved_sizes,
                        root.height(),
                        self.logo.as_ref(),
                        self.logo_width,
                    );
                    0.0
                }
                Page::Welcome => {
                    draw_welcome(&mut ui, root, self.logo.as_ref(), self.logo_width);
                    0.0
                }
                Page::Settings => draw_settings(&mut ui, root, scroll, listening, root.height()),
            }
        };
        // Put the page being left back underneath, then lay the incoming page
        // on top of it at its shifted position.
        self.renderer.set_translate(0.0);
        if let Some(confirm) = self.confirm {
            let mut ui = Ui {
                r: &mut self.renderer,
                p: palette,
                hits: &mut self.hits,
                anims: &mut self.anims,
                mouse,
                clip: root,
            };
            draw_confirm(&mut ui, root, confirm);
        }
        self.renderer.flush();
        if slide != 0.0 {
            let incoming = self.renderer.snapshot();
            if let Some(previous) = self.page_snapshot.take() {
                self.renderer.restore(&previous);
                self.renderer.overlay(&incoming, 0, 255);
                self.page_snapshot = Some(previous);
            }
        }
        self.renderer.present();

        let viewport = self.dip_height - 62.0 - 16.0;
        self.max_scroll = (content_height - viewport).max(0.0);
    }

    /// Mutate panel-local state only, and say what the caller should run next.
    /// Follow the pointer along a slider. The settings file is left alone here;
    /// only the release saves it.
    fn set_slider_at(&mut self, hit: Hit, x: f32) -> bool {
        let Some((_, rect)) = self.hits.iter().find(|(h, _)| *h == hit) else {
            return false;
        };
        let knob = 14.0;
        let left = rect.left + knob / 2.0;
        let width = (rect.width() - knob).max(1.0);
        let progress = ((x - left) / width).clamp(0.0, 1.0);
        let value = (progress * 100.0).round().clamp(1.0, 100.0) as u8;

        let current = state::with(|s| match hit {
            Hit::JpegQuality => s.settings.jpeg_quality,
            Hit::GaussianDensity => s.settings.gaussian_density,
            _ => s.settings.sound_volume,
        });
        if value == current {
            return false;
        }
        state::with(|s| match hit {
            Hit::JpegQuality => s.settings.jpeg_quality = value,
            Hit::GaussianDensity => s.settings.gaussian_density = value,
            _ => s.settings.sound_volume = value,
        });
        true
    }

    /// Note that a page change is starting. The framebuffer still holds the
    /// page being left, so a copy keeps it visible for the slide.
    fn start_page_switch(&mut self, dir: f32) {
        self.page_snapshot = Some(self.renderer.snapshot());
        self.page_t = 0.0;
        self.page_dir = dir;
    }

    fn activate(&mut self, hit: Hit) -> Option<Hit> {
        // A confirmation card only answers its own two buttons.
        if self.confirm.is_some() && !matches!(hit, Hit::ConfirmOk | Hit::ConfirmCancel) {
            return None;
        }
        match hit {
            Hit::Settings => {
                self.start_page_switch(1.0);
                self.page = Page::Settings;
                self.scroll = 0.0;
                self.scroll_target = 0.0;
                None
            }
            Hit::Home => {
                self.start_page_switch(-1.0);
                self.page = Page::Home;
                self.scroll = 0.0;
                self.scroll_target = 0.0;
                None
            }
            Hit::Help => {
                if self.page != Page::Welcome {
                    self.start_page_switch(1.0);
                    self.page = Page::Welcome;
                    self.scroll = 0.0;
                    self.scroll_target = 0.0;
                }
                None
            }
            Hit::WelcomeDone => {
                self.start_page_switch(-1.0);
                self.page = Page::Home;
                self.scroll = 0.0;
                self.scroll_target = 0.0;
                Some(Hit::WelcomeDone)
            }
            other => Some(other),
        }
    }
}

// ---------------------------------------------------------------------------
// State helpers
// ---------------------------------------------------------------------------

fn update(f: impl FnOnce(&mut Settings)) {
    state::with(|s| {
        f(&mut s.settings);
        storage::save_settings(&s.settings);
    });
}

/// Put every preference back to its default. The onboarding flags and the
/// capture history are kept so a reset does not replay the guide.
fn reset_all_settings() {
    crate::autostart::set(false);
    let controller = state::with(|s| {
        let welcome = s.settings.welcome_seen;
        let hint = s.settings.editor_hint_seen;
        let mut defaults = storage::Settings::default();
        defaults.welcome_seen = welcome;
        defaults.editor_hint_seen = hint;
        s.settings = defaults;
        storage::save_settings(&s.settings);
        s.controller
    });
    i18n::init("system");
    Command::ReloadHotkeys.post(controller);
    PANEL.with(|c| {
        if let Some(p) = c.borrow_mut().as_mut() {
            p.scroll = 0.0;
            p.scroll_target = 0.0;
        }
    });
}

/// Repaint the panel if it exists (used after a background update check).
pub fn refresh() {
    invalidate();
}

fn reload_hotkeys() {
    let controller = state::with(|s| s.controller);
    Command::ReloadHotkeys.post(controller);
}

fn set_listening(binding: Option<Bind>) {
    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.listening = binding;
        }
    });
}

fn invalidate() {
    let hwnd = PANEL.with(|c| {
        c.borrow_mut().as_mut().map(|p| {
            p.saved_sizes = None;
            p.hwnd
        })
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Run a settings action. Modal work lives here, outside any panel borrow.
fn action(hit: Hit) {
    let settings = state::with(|s| s.settings.clone());

    match hit {
        Hit::CaptureArea => {
            hide();
            Command::CaptureArea.post(state::with(|s| s.controller));
            return;
        }
        Hit::CaptureFullscreen => {
            hide();
            Command::CaptureFullscreen.post(state::with(|s| s.controller));
            return;
        }
        Hit::LangEn => {
            update(|s| s.language = "en".into());
            i18n::init("en");
        }
        Hit::LangTr => {
            update(|s| s.language = "tr".into());
            i18n::init("tr");
        }
        Hit::ThemeSystem => update(|s| s.theme = ThemeMode::System),
        Hit::ThemeDark => update(|s| s.theme = ThemeMode::Dark),
        Hit::ThemeLight => update(|s| s.theme = ThemeMode::Light),
        Hit::StarGithub => files::open_url(crate::update::REPO_URL),
        Hit::WelcomeDone => update(|s| s.welcome_seen = true),
        Hit::ToggleCopy => update(|s| s.copy_to_clipboard = !s.copy_to_clipboard),
        Hit::ToggleSave => update(|s| s.save_to_file = !s.save_to_file),
        Hit::ToggleCursor => update(|s| s.include_cursor = !s.include_cursor),
        Hit::BlurPixelate => update(|s| s.blur_style = BlurStyle::Pixelate),
        Hit::BlurGaussian => update(|s| s.blur_style = BlurStyle::Gaussian),
        Hit::BlurFrosted => update(|s| s.blur_style = BlurStyle::Frosted),
        Hit::ToggleSound => update(|s| s.play_sound = !s.play_sound),
        Hit::SoundVolume => {
            storage::save_settings(&state::with(|s| s.settings.clone()));
            if state::with(|s| s.settings.play_sound) {
                crate::sound::play_shutter();
            }
        }
        Hit::ToggleToast => update(|s| s.show_toast = !s.show_toast),
        Hit::ToggleAutostart => {
            let enabled = !autostart::is_enabled();
            autostart::set(enabled);
            update(|s| s.start_with_windows = enabled);
        }
        Hit::PickFolder => {
            let owner = PANEL.with(|c| c.borrow().as_ref().map(|p| p.hwnd).unwrap_or_default());
            let current = settings.output_dir().to_string_lossy().to_string();
            if let Some(path) = dialogs::pick_folder(owner, &current) {
                update(|s| s.save_dir = path);
            }
        }
        Hit::PatternShort => update(|s| s.filename_pattern = "clipo_{date}_{time}".into()),
        Hit::PatternLong => update(|s| s.filename_pattern = "Screenshot {date} {time}".into()),
        Hit::PatternPlain => update(|s| s.filename_pattern = "{date}_{time}".into()),
        Hit::FormatPng => update(|s| s.image_format = ImageFormat::Png),
        Hit::FormatJpeg => update(|s| s.image_format = ImageFormat::Jpeg),
        Hit::JpegQuality | Hit::GaussianDensity => {
            storage::save_settings(&state::with(|s| s.settings.clone()));
        }
        Hit::Recent(index) => {
            if let Some(path) = state::with(|s| s.history.get(index).map(|e| e.path.clone())) {
                files::open(&path);
            }
        }
        Hit::RecentReveal(index) => {
            if let Some(path) = state::with(|s| s.history.get(index).map(|e| e.path.clone())) {
                files::reveal(&path);
            }
        }
        Hit::BindArea | Hit::BindFullscreen | Hit::BindPanel | Hit::BindRecord => {
            let bind = match hit {
                Hit::BindArea => Bind::Area,
                Hit::BindFullscreen => Bind::Fullscreen,
                Hit::BindPanel => Bind::Panel,
                _ => Bind::Record,
            };
            set_listening(Some(bind));
            // Stop listening to real hotkeys while recording a new one,
            // otherwise pressing F10 would fire the screenshot overlay.
            Command::DisableHotkeys.post(state::with(|s| s.controller));
        }
        Hit::ResetHotkeys => {
            PANEL.with(|c| {
                if let Some(p) = c.borrow_mut().as_mut() {
                    p.confirm = Some(Confirm::Hotkeys);
                }
            });
        }
        Hit::ResetSettings => {
            PANEL.with(|c| {
                if let Some(p) = c.borrow_mut().as_mut() {
                    p.confirm = Some(Confirm::Settings);
                }
            });
        }
        Hit::CheckUpdates => {
            let controller = state::with(|s| s.controller);
            crate::update::check_now(controller);
        }
        Hit::ConfirmCancel => {
            PANEL.with(|c| {
                if let Some(p) = c.borrow_mut().as_mut() {
                    p.confirm = None;
                }
            });
        }
        Hit::ConfirmOk => {
            let confirm = PANEL.with(|c| c.borrow_mut().as_mut().and_then(|p| p.confirm.take()));
            match confirm {
                Some(Confirm::Settings) => reset_all_settings(),
                Some(Confirm::Hotkeys) => {
                    update(|s| s.hotkeys = storage::HotkeyConfig::default());
                    reload_hotkeys();
                }
                None => {}
            }
        }
        Hit::Record => {
            hide();
            Command::RecordArea.post(state::with(|s| s.controller));
        }
        Hit::HistMinus => {
            update(|s| s.history_limit = s.history_limit.saturating_sub(10).max(10));
            trim_history();
        }
        Hit::HistPlus => {
            update(|s| s.history_limit = (s.history_limit + 10).min(500));
            trim_history();
        }
        Hit::ToggleAutoDelete => {
            update(|s| s.auto_delete = !s.auto_delete);
            crate::retention::sweep();
        }
        Hit::RetMinus => {
            update(|s| s.retention_days = prev_retention(s.retention_days));
            crate::retention::sweep();
        }
        Hit::RetPlus => {
            update(|s| s.retention_days = next_retention(s.retention_days));
            crate::retention::sweep();
        }
        _ => {}
    }
    invalidate();
}

/// Drop recent rows over the configured history limit and save the list.
fn trim_history() {
    state::with(|s| {
        let limit = s.settings.history_limit.max(1) as usize;
        if s.history.len() > limit {
            s.history.truncate(limit);
            storage::save_history(&s.history);
        }
    });
}

/// Retention period choices, in days.
const RETENTION_DAYS: [u32; 7] = [1, 7, 14, 30, 90, 180, 365];

fn next_retention(current: u32) -> u32 {
    RETENTION_DAYS
        .iter()
        .copied()
        .find(|&d| d > current)
        .unwrap_or(*RETENTION_DAYS.last().unwrap())
}

fn prev_retention(current: u32) -> u32 {
    RETENTION_DAYS
        .iter()
        .rev()
        .copied()
        .find(|&d| d < current)
        .unwrap_or(RETENTION_DAYS[0])
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// A minus / value / plus control, for small numeric settings.
fn stepper(
    ui: &mut Ui<'_, Hit>,
    minus: (Hit, &'static str),
    plus: (Hit, &'static str),
    rect: Rect,
    value: &str,
) {
    let size = rect.height();
    let left = Rect::new(rect.left, rect.top, size, size);
    let right = Rect::new(rect.right - size, rect.top, size, size);
    let middle = Rect::new(
        left.right + 4.0,
        rect.top,
        right.left - left.right - 8.0,
        rect.height(),
    );
    ui.button(minus.0, minus.1, left, "-", false);
    ui.text_centered(value, Font::new(TEXT_FAMILY, 11.5).bold(), middle, ui.p.text);
    ui.button(plus.0, plus.1, right, "+", false);
}

fn draw_home(
    ui: &mut Ui<'_, Hit>,
    root: Rect,
    history: &[(String, u32, u32, storage::HistoryKind, Option<u32>, u64)],
    thumbs: &[Option<ID2D1Bitmap>],
    saved_sizes: (u64, u64),
    height: f32,
    logo: Option<&ID2D1Bitmap>,
    logo_width: f32,
) {
    match logo {
        Some(bitmap) => {
            ui.r.bitmap(
                bitmap,
                root.at(20.0, 17.0, logo_width, LOGO_HEIGHT),
            );
        }
        None => {
            ui.text(
                "clipo",
                Font::new(DISPLAY_FAMILY, 20.0).bold(),
                root.at(20.0, 16.0, 160.0, 26.0),
                ui.p.text,
            );
        }
    }
    let tagline = i18n::t("app.tagline");
    ui.text(
        &tagline,
        Font::new(TEXT_FAMILY, 11.0),
        root.at(21.0, 42.0, 200.0, 16.0),
        ui.p.text_faint,
    );

    
    ui.glyph_button(
        Hit::Help,
        "g.help",
        root.at(PANEL_W - 20.0 - 28.0 - 68.0, 14.0, 28.0, 28.0),
        "circle-help",
    );
    ui.glyph_button(
        Hit::StarGithub,
        "g.star",
        root.at(PANEL_W - 20.0 - 28.0 - 34.0, 14.0, 28.0, 28.0),
        "star",
    );
    ui.glyph_button(
        Hit::Settings,
        "g.settings",
        root.at(PANEL_W - 20.0 - 28.0, 14.0, 28.0, 28.0),
        "settings",
    );

    let shot_hotkey = hotkey_label("capture_area");
    ui.action_card(
        Hit::CaptureArea,
        "card.capture",
        root.at(16.0, 78.0, PANEL_W - 32.0, 86.0),
        &i18n::t("panel.capture"),
        &i18n::t("panel.capture_hint"),
        Some(&shot_hotkey),
        true,
    );

    let half = (PANEL_W - 32.0 - 12.0) / 2.0;
    let recording = crate::record::is_recording();
    let record_title = if recording {
        i18n::t("panel.recording")
    } else {
        i18n::t("panel.record")
    };
    let record_chip = if recording {
        i18n::t("recording.stop")
    } else {
        let key = hotkey_label("record_area");
        if key.trim().is_empty() {
            "F9".to_string()
        } else {
            key
        }
    };
    ui.mini_card(
        Hit::Record,
        "card.record",
        root.at(16.0, 174.0, half, 84.0),
        &record_title,
        crate::panel::ui::MiniGlyph::Record,
        Some(&record_chip),
    );
    ui.mini_card(
        Hit::CaptureFullscreen,
        "card.full",
        root.at(16.0 + half + 12.0, 174.0, half, 84.0),
        &i18n::t("panel.fullscreen"),
        crate::panel::ui::MiniGlyph::Screen,
        None,
    );

    ui.section_label(
        root.at(20.0, 274.0, 200.0, 18.0),
        &i18n::t("panel.recent"),
    );

    if history.is_empty() {
        let card = root.at(16.0, 296.0, PANEL_W - 32.0, 150.0);
        ui.card(card, 18.0);
        ui.text_centered(
            &i18n::t("panel.empty"),
            Font::new(TEXT_FAMILY, 12.5).bold(),
            card.at(0.0, 46.0, card.width(), 20.0),
            ui.p.text_muted,
        );
        let hint = i18n::t("panel.empty_hint").replace("{hotkey}", &shot_hotkey);
        ui.text_centered(
            &hint,
            Font::new(TEXT_FAMILY, 11.0),
            card.at(0.0, 70.0, card.width(), 20.0),
            ui.p.text_faint,
        );
    } else {
        let mut y = 296.0;
        for (index, (path, w, h, kind, duration, size)) in history.iter().enumerate() {
            let row = root.at(16.0, y, PANEL_W - 32.0, 64.0);
            let (hovered, t) = ui.interact_at(Hit::Recent(index), "row.recent", index as u32, row);
            ui.card_hover(row, 16.0, t);
            let thumb = row.at(8.0, 8.0, 84.0, 48.0);
            ui.r.fill_round(thumb, 11.0, ui.p.surface_active);

            match thumbs.get(index).and_then(|t| t.as_ref()) {
                Some(bitmap) => {
                    // Already cropped, scaled and corner-rounded.
                    ui.r.bitmap(bitmap, thumb);
                }
                None => {
                    let label = if *kind == storage::HistoryKind::Recording {
                        "MP4"
                    } else {
                        "PNG"
                    };
                    ui.text_centered(label, Font::new(TEXT_FAMILY, 9.5), thumb, ui.p.text_faint);
                }
            }

            let name = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            ui.text(
                &name,
                Font::new(TEXT_FAMILY, 12.0),
                row.at(102.0, 14.0, row.width() - 122.0, 18.0),
                ui.p.text,
            );
            let meta = if *kind == storage::HistoryKind::Recording {
                format!(
                    "{}  -  {}",
                    format_duration(duration.unwrap_or(0) as u64),
                    format_size(*size)
                )
            } else {
                format!("{w} × {h}")
            };
            ui.text(
                &meta,
                Font::new(TEXT_FAMILY, 10.5),
                row.at(102.0, 34.0, row.width() - 122.0, 16.0),
                ui.p.text_faint,
            );
            // A folder button on hover; a plain click opens the file itself.
            if hovered {
                let button = Rect::new(row.right - 44.0, row.top + 18.0, 28.0, 28.0);
                ui.glyph_button(Hit::RecentReveal(index), "g.reveal", button, "folder");
            }
            y += 72.0;
        }
    }

    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    ui.text(
        &version,
        Font::new(TEXT_FAMILY, 10.5),
        root.at(20.0, height - 30.0, 80.0, 16.0),
        ui.p.text_faint,
    );

    // Saved disk usage, kept apart for images and videos.
    let (image_bytes, video_bytes) = saved_sizes;
    let images = format!("{} {}", i18n::t("panel.images"), format_size(image_bytes));
    let videos = format!("{} {}", i18n::t("panel.videos"), format_size(video_bytes));
    let sep = "·";
    let small = Font::new(TEXT_FAMILY, 10.5);
    let (iw, _) = ui.r.measure(&images, &small, 10_000.0);
    let (vw, _) = ui.r.measure(&videos, &small, 10_000.0);
    let (sw, _) = ui.r.measure(sep, &small, 10_000.0);
    let gap = 6.0;
    let total = iw + vw + sw + gap * 2.0;
    let mut x = (root.right - 20.0 - total).max(92.0);
    let y = height - 30.0;
    ui.text(
        &images,
        small.clone(),
        Rect::new(x, y, iw + 1.0, 16.0),
        ui.p.text_faint,
    );
    x += iw + gap;
    ui.text(
        sep,
        small.clone(),
        Rect::new(x, y, sw + 1.0, 16.0),
        ui.p.text_faint,
    );
    x += sw + gap;
    ui.text(
        &videos,
        small,
        Rect::new(x, y, vw + 1.0, 16.0),
        ui.p.text_faint,
    );
}

/// Confirmation modal over the whole panel: dim background, a rounded card
/// with a title and body, and Cancel / Reset buttons.
fn draw_confirm(ui: &mut Ui<'_, Hit>, root: Rect, confirm: Confirm) {
    ui.r
        .fill_round(root, RADIUS, crate::theme::Rgba::rgb(0x000000).alpha(0.55));
    let (title_key, body_key) = match confirm {
        Confirm::Settings => (
            "confirm.reset_settings.title",
            "confirm.reset_settings.body",
        ),
        Confirm::Hotkeys => ("confirm.reset_hotkeys.title", "confirm.reset_hotkeys.body"),
    };
    let title = i18n::t(title_key);
    let body = i18n::t(body_key);
    let w = 308.0;
    let x = (PANEL_W - w) / 2.0;
    let body_font = Font::new(TEXT_FAMILY, 11.0).wrapped();
    let (_, body_h) = ui.r.measure(&body, &body_font, w - 40.0);
    let body_h = body_h.max(15.0);
    let card_h = 18.0 + 22.0 + 8.0 + body_h + 18.0 + 34.0 + 20.0;
    let top = ((root.height() - card_h) / 2.0).max(20.0);
    let card = Rect::new(x, top, w, card_h);
    ui.card(card, 18.0);
    ui.text(
        &title,
        Font::new(TEXT_FAMILY, 14.0).bold(),
        Rect::new(x + 20.0, top + 18.0, w - 40.0, 20.0),
        ui.p.text,
    );
    ui.text(
        &body,
        body_font,
        Rect::new(x + 20.0, top + 44.0, w - 40.0, body_h),
        ui.p.text_muted,
    );
    let bw = 126.0;
    let bh = 34.0;
    let by = top + card_h - 20.0 - bh;
    ui.button(
        Hit::ConfirmCancel,
        "b.confirm.cancel",
        Rect::new(x + 20.0, by, bw, bh),
        &i18n::t("confirm.cancel"),
        false,
    );
    ui.button(
        Hit::ConfirmOk,
        "b.confirm.ok",
        Rect::new(x + w - 20.0 - bw, by, bw, bh),
        &i18n::t("confirm.ok"),
        true,
    );
}

/// "just now", "5 min ago" and so on for the update check line.
fn checked_ago(ts: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let diff = (now - ts).max(0);
    if diff < 60 {
        i18n::t("settings.checked_just_now")
    } else if diff < 3600 {
        i18n::t("settings.checked_minutes_ago").replace("{n}", &(diff / 60).to_string())
    } else if diff < 86_400 {
        i18n::t("settings.checked_hours_ago").replace("{n}", &(diff / 3600).to_string())
    } else {
        i18n::t("settings.checked_days_ago").replace("{n}", &(diff / 86_400).to_string())
    }
}

/// The first-run guide: four short cards and a Got it button. Opened again
/// from the "?" button in the Home header.
fn draw_welcome(ui: &mut Ui<'_, Hit>, root: Rect, logo: Option<&ID2D1Bitmap>, logo_width: f32) {
    match logo {
        Some(bitmap) => {
            ui.r.bitmap(bitmap, root.at(20.0, 16.0, logo_width, LOGO_HEIGHT));
        }
        None => {
            ui.text(
                "clipo",
                Font::new(DISPLAY_FAMILY, 20.0).bold(),
                root.at(20.0, 16.0, 160.0, 26.0),
                ui.p.text,
            );
        }
    }
    ui.text(
        &i18n::t("welcome.title"),
        Font::new(DISPLAY_FAMILY, 19.0).bold(),
        root.at(20.0, 46.0, PANEL_W - 40.0, 28.0),
        ui.p.text,
    );
    let subtitle = i18n::t("welcome.subtitle");
    let sub_font = Font::new(TEXT_FAMILY, 11.0).wrapped();
    let (_, sub_h) = ui.r.measure(&subtitle, &sub_font, PANEL_W - 40.0);
    let sub_h = sub_h.max(16.0);
    ui.text(&subtitle, sub_font, root.at(20.0, 76.0, PANEL_W - 40.0, sub_h), ui.p.text_muted);
    let mut y = 76.0 + sub_h + 14.0;

    let shot_hotkey = hotkey_label("capture_area");
    let full_hotkey = hotkey_label("capture_fullscreen");
    welcome_card(
        ui,
        &mut y,
        &i18n::t("welcome.shot_title"),
        Some(&shot_hotkey),
        &i18n::t("welcome.shot_hint"),
    );
    welcome_card(
        ui,
        &mut y,
        &i18n::t("welcome.full_title"),
        Some(&full_hotkey),
        &i18n::t("welcome.full_hint"),
    );
    welcome_card(
        ui,
        &mut y,
        &i18n::t("welcome.edit_title"),
        Some("1-5"),
        &i18n::t("welcome.edit_hint"),
    );
    welcome_card(
        ui,
        &mut y,
        &i18n::t("welcome.move_title"),
        Some("Space"),
        &i18n::t("welcome.move_hint"),
    );
    welcome_card(
        ui,
        &mut y,
        &i18n::t("welcome.tray_title"),
        None,
        &i18n::t("welcome.tray_hint"),
    );

    let button_w = 140.0;
    let button = Rect::new((PANEL_W - button_w) / 2.0, y + 6.0, button_w, 38.0);
    ui.button(
        Hit::WelcomeDone,
        "b.welcome",
        button,
        &i18n::t("welcome.got_it"),
        true,
    );
    let reopen = i18n::t("welcome.reopen");
    let reopen_font = Font::new(TEXT_FAMILY, 10.0).wrapped();
    let (_, rh) = ui.r.measure(&reopen, &reopen_font, PANEL_W - 48.0);
    ui.text(
        &reopen,
        reopen_font,
        Rect::new(24.0, button.bottom + 10.0, PANEL_W - 48.0, rh.max(14.0)),
        ui.p.text_faint,
    );
}

fn welcome_card(
    ui: &mut Ui<'_, Hit>,
    y: &mut f32,
    title: &str,
    chip: Option<&str>,
    hint: &str,
) {
    let x = 16.0;
    let w = PANEL_W - 32.0;
    let hint_font = Font::new(TEXT_FAMILY, 11.0).wrapped();
    let inner = w - 28.0;
    let (_, hint_h) = ui.r.measure(hint, &hint_font, inner);
    let hint_h = hint_h.max(15.0);
    let card_h = 34.0 + hint_h + 12.0;
    let card = Rect::new(x, *y, w, card_h);
    ui.card(card, 14.0);
    ui.text(
        title,
        Font::new(TEXT_FAMILY, 12.5).bold(),
        Rect::new(x + 14.0, *y + 11.0, w - 140.0, 18.0),
        ui.p.text,
    );
    if let Some(chip) = chip {
        let cw = (16.0 + chip.chars().count() as f32 * 7.0).max(34.0);
        let chip_rect = Rect::new(x + w - 14.0 - cw, *y + 9.0, cw, 22.0);
        ui.chip(chip_rect, chip, false);
    }
    ui.text(
        hint,
        hint_font,
        Rect::new(x + 14.0, *y + 34.0, inner, hint_h),
        ui.p.text_muted,
    );
    *y += card_h + 8.0;
}

fn draw_settings(
    ui: &mut Ui<'_, Hit>,
    root: Rect,
    scroll: f32,
    listening: Option<Bind>,
    height: f32,
) -> f32 {
    ui.glyph_button(
        Hit::Home,
        "g.back",
        root.at(14.0, 14.0, 28.0, 28.0),
        "chevron-left",
    );
    ui.text(
        &i18n::t("settings.title"),
        Font::new(DISPLAY_FAMILY, 16.0).bold(),
        root.at(50.0, 16.0, 200.0, 24.0),
        ui.p.text,
    );

    let content = Rect::new(16.0, 62.0, PANEL_W - 32.0, height - 62.0 - 16.0);
    ui.r.push_clip(content);
    ui.clip = content;

    let settings = state::with(|s| s.settings.clone());
    let mut y = content.top - scroll;

    // -- general ------------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.general"));
    let mut col = card(ui, content, y, &[54.0, 54.0, 54.0, 54.0]);
    let mut ry = col.top;

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.language"), None, true);
    let seg = Rect::new(row.right - 96.0, row.top + 13.0, 96.0, 28.0);
    let selected = if settings.language == "tr" { 1 } else { 0 };
    ui.segmented(&[Hit::LangEn, Hit::LangTr], seg, &["EN", "TR"], selected);
    ry += 54.0;

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.theme"), None, true);
    let seg = Rect::new(row.right - 186.0, row.top + 13.0, 186.0, 28.0);
    let selected = match settings.theme {
        ThemeMode::System => 0,
        ThemeMode::Dark => 1,
        ThemeMode::Light => 2,
    };
    let sys = i18n::t("settings.theme.system");
    let dark = i18n::t("settings.theme.dark");
    let light = i18n::t("settings.theme.light");
    ui.segmented(
        &[Hit::ThemeSystem, Hit::ThemeDark, Hit::ThemeLight],
        seg,
        &[sys.as_str(), dark.as_str(), light.as_str()],
        selected,
    );
    ry += 54.0;

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row_reserved(
        ui,
        row,
        &i18n::t("settings.history_limit"),
        Some(&i18n::t("settings.history_limit.hint")),
        true,
        124.0,
    );
    stepper(
        ui,
        (Hit::HistMinus, "s.hist.minus"),
        (Hit::HistPlus, "s.hist.plus"),
        Rect::new(row.right - 112.0, row.top + 13.0, 112.0, 28.0),
        &settings.history_limit.to_string(),
    );
    ry += 54.0;

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(
        ui,
        row,
        &i18n::t("settings.start_with_windows"),
        Some(&i18n::t("settings.start_with_windows.hint")),
        false,
    );
    ui.toggle(
        Hit::ToggleAutostart,
        "h.autostart",
        "v.autostart",
        Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
        autostart::is_enabled(),
    );
    y = col.bottom + 18.0;

    // -- capture ------------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.capture"));
    let capture_rows: &[f32] = if settings.blur_style == BlurStyle::Gaussian {
        &[54.0, 54.0, 44.0]
    } else {
        &[54.0, 54.0]
    };
    col = card(ui, content, y, capture_rows);
    let mut ry = col.top;
    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.include_cursor"), None, true);
    ui.toggle(
        Hit::ToggleCursor,
        "h.cursor",
        "v.cursor",
        Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
        settings.include_cursor,
    );
    ry += 54.0;

    // The Blur tool's look, used the next time the quick editor opens.
    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.blur_style"), None, false);
    let seg = Rect::new(row.right - 186.0, row.top + 13.0, 186.0, 28.0);
    let selected = match settings.blur_style {
        BlurStyle::Pixelate => 0,
        BlurStyle::Gaussian => 1,
        BlurStyle::Frosted => 2,
    };
    let pixel = i18n::t("settings.blur.pixelate");
    let smooth = i18n::t("settings.blur.gaussian");
    let frosted = i18n::t("settings.blur.frosted");
    ui.segmented(
        &[Hit::BlurPixelate, Hit::BlurGaussian, Hit::BlurFrosted],
        seg,
        &[pixel.as_str(), smooth.as_str(), frosted.as_str()],
        selected,
    );
    ry += 54.0;

    // Gaussian strength only matters while the Gaussian style is picked.
    if settings.blur_style == BlurStyle::Gaussian {
        let row = Rect::new(col.left, ry, col.width(), 44.0);
        ui.text(
            &i18n::t("settings.gaussian_density"),
            Font::new(TEXT_FAMILY, 11.0),
            row.at(16.0, 14.0, 130.0, 16.0),
            ui.p.text_muted,
        );
        let value = settings.gaussian_density;
        ui.slider(
            Hit::GaussianDensity,
            "h.gauss",
            Rect::new(row.left + 150.0, row.top + 8.0, row.width() - 206.0, 28.0),
            value,
        );
        let percent = format!("{value}%");
        ui.text(
            &percent,
            Font::new(TEXT_FAMILY, 11.0),
            row.at(row.width() - 46.0, 14.0, 42.0, 16.0),
            ui.p.text_faint,
        );
        ry += 44.0;
    }
    let _ = ry;
    y = col.bottom + 18.0;

    // -- output -------------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.output"));
    let mut output_rows: Vec<f32> = if settings.save_to_file {
        let mut rows = vec![54.0, 54.0, 62.0, 80.0, 54.0];
        if settings.image_format == ImageFormat::Jpeg {
            rows.push(44.0);
        }
        rows
    } else {
        vec![54.0, 54.0]
    };
    output_rows.push(54.0);
    if settings.auto_delete {
        output_rows.push(54.0);
    }
    col = card(ui, content, y, &output_rows);
    let mut ry = col.top;

    let toggles = [
        (
            Hit::ToggleCopy,
            "settings.copy_clipboard",
            "settings.copy_clipboard.hint",
            settings.copy_to_clipboard,
            "h.copy",
            "v.copy",
        ),
        (
            Hit::ToggleSave,
            "settings.save_file",
            "settings.save_file.hint",
            settings.save_to_file,
            "h.save",
            "v.save",
        ),
    ];

    for (hit, label, hint, value, hover_key, value_key) in toggles {
        let row = Rect::new(col.left, ry, col.width(), 54.0);
        let hint = if hint.is_empty() {
            None
        } else {
            Some(i18n::t(hint))
        };
        setting_row(ui, row, &i18n::t(label), hint.as_deref(), true);
        ui.toggle(
            hit,
            hover_key,
            value_key,
            Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
            value,
        );
        ry += 54.0;
    }

    // The folder and the name only matter when a file is written.
    if settings.save_to_file {
        let row = Rect::new(col.left, ry, col.width(), 62.0);
        let folder = settings.output_dir().to_string_lossy().to_string();
        setting_row(ui, row, &i18n::t("settings.save_dir"), Some(&folder), true);
        ui.button(
            Hit::PickFolder,
            "b.folder",
            Rect::new(row.right - 76.0, row.top + 16.0, 76.0, 28.0),
            &i18n::t("settings.browse"),
            false,
        );
        ry += 62.0;

        let row = Rect::new(col.left, ry, col.width(), 80.0);
        setting_row(
            ui,
            row,
            &i18n::t("settings.filename"),
            None,
            false,
        );
        let chips = [
            (Hit::PatternShort, "clipo_{date}_{time}"),
            (Hit::PatternLong, "clipo_{date}"),
            (Hit::PatternPlain, "{date}_{time}"),
        ];
        let mut x = col.left + 4.0;
        for (hit, pattern) in chips {
            let w = 14.0 + pattern.chars().count() as f32 * 5.9;
            let chip = Rect::new(x, row.top + 48.0, w, 24.0);
            ui.interact(hit, "chip.pattern", chip);
            ui.chip(chip, pattern, settings.filename_pattern == pattern);
            x += w + 6.0;
        }
        ry += 80.0;

        // Format and quality are file concerns too.
        let row = Rect::new(col.left, ry, col.width(), 54.0);
        setting_row(ui, row, &i18n::t("settings.image_format"), None, true);
        let seg = Rect::new(row.right - 130.0, row.top + 13.0, 130.0, 28.0);
        let selected = match settings.image_format {
            ImageFormat::Jpeg => 1,
            _ => 0,
        };
        let png = i18n::t("settings.format.png");
        let jpeg = i18n::t("settings.format.jpeg");
        ui.segmented(
            &[Hit::FormatPng, Hit::FormatJpeg],
            seg,
            &[png.as_str(), jpeg.as_str()],
            selected,
        );
        ry += 54.0;

        if settings.image_format == ImageFormat::Jpeg {
            let row = Rect::new(col.left, ry, col.width(), 44.0);
            ui.text(
                &i18n::t("settings.quality"),
                Font::new(TEXT_FAMILY, 11.0),
                row.at(16.0, 14.0, 110.0, 16.0),
                ui.p.text_muted,
            );
            let quality = settings.jpeg_quality;
            ui.slider(
                Hit::JpegQuality,
                "h.quality",
                Rect::new(row.left + 116.0, row.top + 8.0, row.width() - 172.0, 28.0),
                quality,
            );
            let percent = format!("{quality}%");
            ui.text(
                &percent,
                Font::new(TEXT_FAMILY, 11.0),
                row.at(row.width() - 46.0, 14.0, 42.0, 16.0),
                ui.p.text_faint,
            );
            ry += 44.0;
        }
    }

    // Auto retention: old screenshots and recordings clipo saved get removed.
    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(
        ui,
        row,
        &i18n::t("settings.auto_delete"),
        None,
        settings.auto_delete,
    );
    ui.toggle(
        Hit::ToggleAutoDelete,
        "h.autodelete",
        "v.autodelete",
        Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
        settings.auto_delete,
    );
    ry += 54.0;

    if settings.auto_delete {
        let row = Rect::new(col.left, ry, col.width(), 54.0);
        setting_row(ui, row, &i18n::t("settings.retention"), None, false);
        let days = settings.retention_days;
        let label = if days == 1 {
            i18n::t("settings.retention.one")
        } else {
            i18n::t("settings.retention.days").replace("{n}", &days.to_string())
        };
        stepper(
            ui,
            (Hit::RetMinus, "s.ret.minus"),
            (Hit::RetPlus, "s.ret.plus"),
            Rect::new(row.right - 142.0, row.top + 13.0, 142.0, 28.0),
            &label,
        );
    }

    y = col.bottom + 18.0;

    // -- feedback -----------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.feedback"));
    let feedback_rows: &[f32] = if settings.play_sound {
        &[54.0, 44.0, 54.0]
    } else {
        &[54.0, 54.0]
    };
    col = card(ui, content, y, feedback_rows);
    let mut ry = col.top;

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.play_sound"), None, true);
    ui.toggle(
        Hit::ToggleSound,
        "h.sound",
        "v.sound",
        Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
        settings.play_sound,
    );
    ry += 54.0;

    // The slider only means something while the click is on.
    if settings.play_sound {
        let row = Rect::new(col.left, ry, col.width(), 44.0);
        ui.text(
            &i18n::t("settings.sound_volume"),
            Font::new(TEXT_FAMILY, 11.0),
            row.at(16.0, 14.0, 90.0, 16.0),
            ui.p.text_muted,
        );
        let value = settings.sound_volume;
        ui.slider(
            Hit::SoundVolume,
            "h.volume",
            Rect::new(row.left + 96.0, row.top + 8.0, row.width() - 152.0, 28.0),
            value,
        );
        let percent = format!("{value}%");
        ui.text(
            &percent,
            Font::new(TEXT_FAMILY, 11.0),
            row.at(row.width() - 46.0, 14.0, 42.0, 16.0),
            ui.p.text_faint,
        );
        ry += 44.0;
    }

    let row = Rect::new(col.left, ry, col.width(), 54.0);
    setting_row(ui, row, &i18n::t("settings.show_toast"), None, false);
    ui.toggle(
        Hit::ToggleToast,
        "h.toast",
        "v.toast",
        Rect::new(row.right - 46.0, row.top + 14.0, 46.0, 26.0),
        settings.show_toast,
    );
    y = col.bottom + 18.0;

    // -- shortcuts ----------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.hotkeys"));
    col = card(ui, content, y, &[50.0, 50.0, 50.0, 50.0, 46.0]);
    let mut ry = col.top;

    let binds = [
        (
            Hit::BindArea,
            "settings.hotkeys.capture_area",
            settings.hotkeys.capture_area.clone(),
            Bind::Area,
            "b.hk.area",
        ),
        (
            Hit::BindFullscreen,
            "settings.hotkeys.capture_fullscreen",
            settings.hotkeys.capture_fullscreen.clone(),
            Bind::Fullscreen,
            "b.hk.full",
        ),
        (
            Hit::BindPanel,
            "settings.hotkeys.open_panel",
            settings.hotkeys.open_panel.clone(),
            Bind::Panel,
            "b.hk.panel",
        ),
        (
            Hit::BindRecord,
            "settings.hotkeys.record_area",
            settings.hotkeys.record_area.clone(),
            Bind::Record,
            "b.hk.record",
        ),
    ];

    for (hit, label, value, bind, key) in binds {
        let row = Rect::new(col.left, ry, col.width(), 50.0);
        setting_row(ui, row, &i18n::t(label), None, true);
        let active = listening == Some(bind);
        let text = if active {
            i18n::t("settings.hotkeys.press")
        } else if value.trim().is_empty() {
            i18n::t("settings.hotkeys.none")
        } else {
            value
        };
        let w = (18.0 + text.chars().count() as f32 * 7.2).max(66.0);
        let chip = Rect::new(row.right - w, row.top + 13.0, w, 26.0);
        ui.interact(hit, key, chip);
        ui.chip(chip, &text, active);
        ry += 50.0;
    }

    ui.button(
        Hit::ResetHotkeys,
        "b.reset",
        Rect::new(col.left + 8.0, ry + 6.0, 150.0, 30.0),
        &i18n::t("settings.hotkeys.reset"),
        false,
    );
    y = col.bottom + 18.0;

    // -- about --------------------------------------------------------------
    y = section(ui, content, y, &i18n::t("settings.section.about"));
    ui.text(
        &format!(
            "{} {}",
            i18n::t("settings.about.version"),
            env!("CARGO_PKG_VERSION")
        ),
        Font::new(TEXT_FAMILY, 11.5),
        Rect::new(content.left + 4.0, y, content.width(), 18.0),
        ui.p.text_muted,
    );
    ui.text(
        &i18n::t("settings.about.text"),
        Font::new(TEXT_FAMILY, 11.0).wrapped(),
        Rect::new(content.left + 4.0, y + 22.0, content.width() - 8.0, 40.0),
        ui.p.text_faint,
    );
    y += 72.0;
    let status = crate::update::status();
    let mut when = if status.checking {
        i18n::t("settings.checking_updates")
    } else {
        match status.last_check {
            Some(ts) => {
                let text = i18n::t("settings.last_update_check");
                text.replace("{when}", &checked_ago(ts))
            }
            None => i18n::t("settings.last_update_never"),
        }
    };
    if status.failed && !status.checking {
        when = format!("{when} · {}", i18n::t("settings.update_failed"));
    }
    ui.text(
        &when,
        Font::new(TEXT_FAMILY, 10.5),
        Rect::new(content.left + 4.0, y, content.width() - 8.0, 16.0),
        ui.p.text_faint,
    );
    y += 22.0;
    let check = if status.checking {
        i18n::t("settings.checking_updates")
    } else {
        i18n::t("settings.check_updates")
    };
    let check_w = (36.0 + check.chars().count() as f32 * 7.4).max(120.0);
    ui.button(
        Hit::CheckUpdates,
        "b.check_updates",
        Rect::new(content.left + 4.0, y, check_w, 32.0),
        &check,
        false,
    );
    y += 42.0;
    let star = i18n::t("settings.star_github");
    let star_w = (36.0 + star.chars().count() as f32 * 7.4).max(120.0);
    ui.button(
        Hit::StarGithub,
        "b.star",
        Rect::new(content.left + 4.0, y, star_w, 32.0),
        &star,
        false,
    );
    y += 42.0;
    let reset = i18n::t("settings.reset_settings");
    let reset_w = (36.0 + reset.chars().count() as f32 * 7.4).max(120.0);
    ui.button(
        Hit::ResetSettings,
        "b.reset_settings",
        Rect::new(content.left + 4.0, y, reset_w, 32.0),
        &reset,
        false,
    );
    y += 50.0;

    ui.clip = root;
    ui.r.pop_clip();

    // `y` starts at content.top - scroll, so add scroll back to report the
    // unscrolled content height.
    y + scroll - content.top
}

/// A section heading, with the gap that keeps it visually attached to its card.
fn section(ui: &mut Ui<'_, Hit>, content: Rect, y: f32, label: &str) -> f32 {
    ui.section_label(
        Rect::new(content.left + 4.0, y + 8.0, content.width(), 16.0),
        label,
    );
    y + 30.0
}

/// Draw a card tall enough for `rows` and return the padded column inside it.
fn card(ui: &mut Ui<'_, Hit>, content: Rect, y: f32, rows: &[f32]) -> Rect {
    let height = rows.iter().sum::<f32>() + 8.0;
    let outer = Rect::new(content.left, y, content.width(), height);
    ui.card(outer, 16.0);
    Rect::new(
        outer.left + 12.0,
        outer.top + 4.0,
        outer.width() - 24.0,
        outer.height() - 8.0,
    )
}

fn setting_row(ui: &mut Ui<'_, Hit>, row: Rect, label: &str, hint: Option<&str>, divider: bool) {
    setting_row_reserved(ui, row, label, hint, divider, 100.0);
}

/// Same as `setting_row`, but leaves `hint_reserve` px free on the right for
/// a wider control (a stepper) so long hints cannot run underneath it.
fn setting_row_reserved(
    ui: &mut Ui<'_, Hit>,
    row: Rect,
    label: &str,
    hint: Option<&str>,
    divider: bool,
    hint_reserve: f32,
) {
    let label_y = if hint.is_some() { 10.0 } else { 18.0 };
    ui.text(
        label,
        Font::new(TEXT_FAMILY, 12.5),
        row.at(4.0, label_y, (row.width() - 120.0).max(40.0), 18.0),
        ui.p.text,
    );
    if let Some(hint) = hint {
        let max_w = (row.width() - hint_reserve).max(40.0);
        let font = Font::new(TEXT_FAMILY, 10.5);
        let (measured, _) = ui.r.measure(hint, &font, 10_000.0);
        let shown = if measured <= max_w {
            hint.to_string()
        } else {
            let chars: Vec<char> = hint.chars().collect();
            let mut lo = 0usize;
            let mut hi = chars.len();
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                let mut candidate: String = chars[..mid].iter().collect();
                candidate.push('…');
                let (w, _) = ui.r.measure(&candidate, &font, 10_000.0);
                if w <= max_w {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let mut out: String = chars[..lo].iter().collect();
            out.push('…');
            out
        };
        ui.text(
            &shown,
            font,
            row.at(4.0, 29.0, max_w, 16.0),
            ui.p.text_faint,
        );
    }
    if divider {
        ui.divider(row.left + 4.0, row.top + row.height() - 1.0, row.width() - 8.0);
    }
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

fn format_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn hotkey_label(which: &str) -> String {
    state::with(|s| {
        let spec = match which {
            "capture_fullscreen" => &s.settings.hotkeys.capture_fullscreen,
            "record_area" => &s.settings.hotkeys.record_area,
            _ => &s.settings.hotkeys.capture_area,
        };
        if spec.trim().is_empty() {
            i18n::t("settings.hotkeys.none")
        } else {
            spec.clone()
        }
    })
}

pub fn palette() -> theme::Palette {
    let mode = state::with(|s| s.settings.theme);
    match mode {
        ThemeMode::Light => theme::LIGHT,
        ThemeMode::Dark => theme::DARK,
        ThemeMode::System => {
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
    let path = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let name = HSTRING::from("AppsUseLightTheme");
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

fn anchor_position(width: i32, height: i32) -> (i32, i32) {
    // Monitor rectangles are physical pixels for this process; SPI_GETWORKAREA
    // is not, so it is deliberately avoided.
    let work = crate::monitor::primary()
        .map(|m| m.work)
        .unwrap_or(crate::monitor::RectI::new(0, 0, 1920, 1080));
    let margin = 12;
    (
        work.x + work.w - width - margin,
        work.y + work.h - height - margin,
    )
}

unsafe fn apply_chrome(hwnd: HWND) {
    unsafe {
        let dark = windows::core::BOOL::from(palette().is_dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        );

        // The window surface is per-pixel alpha, so the rounded outline comes
        // from the drawing itself (see paint).

    }
}

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

enum KeyResult {
    Ignore,
    Redraw,
    Close,
}

fn on_key(vk: u32) -> KeyResult {
    let listening = PANEL.with(|c| c.borrow().as_ref().and_then(|p| p.listening));
    let Some(bind) = listening else {
        return if vk == 0x1B {
            KeyResult::Close
        } else {
            KeyResult::Ignore
        };
    };

    if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C) {
        return KeyResult::Ignore;
    }
    if vk == 0x1B {
        set_listening(None);
        Command::EnableHotkeys.post(state::with(|s| s.controller));
        return KeyResult::Redraw;
    }

    let spec = hotkeys::format(modifier_state(), vk);
    update(|s| match bind {
        Bind::Area => s.hotkeys.capture_area = spec.clone(),
        Bind::Fullscreen => s.hotkeys.capture_fullscreen = spec.clone(),
        Bind::Panel => s.hotkeys.open_panel = spec.clone(),
        Bind::Record => s.hotkeys.record_area = spec.clone(),
    });
    reload_hotkeys();
    set_listening(None);
    KeyResult::Redraw
}

fn modifier_state() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
    let mut mods = 0u32;
    unsafe {
        if GetKeyState(0x11) < 0 {
            mods |= MOD_CONTROL.0;
        }
        if GetKeyState(0x10) < 0 {
            mods |= MOD_SHIFT.0;
        }
        if GetKeyState(0x12) < 0 {
            mods |= MOD_ALT.0;
        }
        if GetKeyState(0x5B) < 0 || GetKeyState(0x5C) < 0 {
            mods |= MOD_WIN.0;
        }
    }
    mods
}

// ---------------------------------------------------------------------------
// Window procedure
// ---------------------------------------------------------------------------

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
            WM_TIMER if wparam.0 == TIMER_ANIM => {
                let mut apply: Option<(i32, i32, i32, i32, u8, bool, bool)> = None;
                PANEL.with(|cell| {
                    if let Some(panel) = cell.borrow_mut().as_mut() {
                        let now = Instant::now();
                        let dt = (now - panel.last_tick).as_secs_f32().clamp(0.001, 0.03);
                        panel.last_tick = now;
                        let mut moving = panel.anims.step(dt);

                        // Smooth wheel scrolling.
                        let diff = panel.scroll_target - panel.scroll;
                        if diff.abs() > 0.5 {
                            panel.scroll += diff * (dt * 16.0).clamp(0.0, 1.0);
                            moving = true;
                        } else {
                            panel.scroll = panel.scroll_target;
                        }

                        if panel.open < 1.0 {
                            panel.open = (panel.open + dt / 0.16).min(1.0);
                        }
                        // Page transition: 0 -> 1, then the stale frame is
                        // dropped so the copy does not sit in memory.
                        if panel.page_t < 1.0 {
                            panel.page_t = (panel.page_t + dt / 0.20).min(1.0);
                            moving = true;
                            if panel.page_t >= 1.0 {
                                panel.page_snapshot = None;
                            }
                        }
                        let eased = ui::ease_out(panel.open);
                        let alpha = (eased * 255.0) as u8;
                        // Layered presentation carries its own alpha; mixing
                        // this with SetLayeredWindowAttributes breaks it.
                        panel.renderer.set_window_alpha(alpha);
                        let offset = ((1.0 - eased) * 14.0) as i32;
                        let width = (PANEL_W * panel.scale).round() as i32;
                        let height = (panel.dip_height * panel.scale).round() as i32;
                        let x = panel.base.0;
                        let y = panel.base.1 + offset;
                        let moved = panel.placed != (x, y, width, height);
                        panel.placed = (x, y, width, height);
                        apply = Some((
                            x,
                            y,
                            width,
                            height,
                            alpha,
                            !moving && panel.open >= 1.0,
                            moved,
                        ));
                    }
                });

                if let Some((x, y, w, h, _alpha, settle, moved)) = apply {
                    if moved {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            x,
                            y,
                            w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    if settle {
                        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                        fine_timer(false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let pos = client_point(lparam);
                let mut changed = false;
                // A slider keeps following the pointer while the button is down.
                let still_down = (wparam.0 & 0x0001) != 0;
                let dragging = PANEL.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(panel) = guard.as_mut() else { return false };
                    // A release outside the window never reaches us, so drop
                    // the drag as soon as the button is seen up.
                    if !still_down {
                        panel.drag = None;
                        return false;
                    }
                    match panel.drag {
                        Some(hit @ (Hit::SoundVolume | Hit::JpegQuality | Hit::GaussianDensity)) => {
                            panel.set_slider_at(hit, pos.0)
                        }
                        _ => false,
                    }
                });
                if dragging {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    arm_animation(hwnd);
                    return LRESULT(0);
                }
                PANEL.with(|cell| {
                    if let Some(panel) = cell.borrow_mut().as_mut() {
                        let hit = panel.hit_at(pos.0, pos.1);
                        panel.mouse = pos;
                        if panel.hover != hit {
                            panel.hover = hit;
                            changed = true;
                        }
                    }
                });
                if changed {
                    // Keep the animation timer alive: it stops once everything
                    // settles, and hover fades need it running again.
                    arm_animation(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = PANEL.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|panel| panel.hover.is_some())
                        .unwrap_or(false)
                });
                let which = if hand { IDC_HAND } else { IDC_ARROW };
                if let Ok(cursor) = LoadCursorW(None, which) {
                    let _ = SetCursor(Some(cursor));
                }
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let pos = client_point(lparam);
                let grabbed = PANEL.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(panel) = guard.as_mut() else { return false };
                    if panel.confirm.is_some() {
                        return false;
                    }
                    panel.drag = None;
                    match panel.hit_at(pos.0, pos.1) {
                        Some(hit @ (Hit::SoundVolume | Hit::JpegQuality | Hit::GaussianDensity)) => {
                            panel.drag = Some(hit);
                            panel.set_slider_at(hit, pos.0)
                        }
                        _ => false,
                    }
                });
                if grabbed {
                    arm_animation(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let pos = client_point(lparam);
                let was_dragging = PANEL.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    guard.as_mut().and_then(|p| p.drag.take())
                });
                if let Some(hit) = was_dragging {
                    // Dragging only changes the value; the release is what
                    // writes it to disk (and previews the click).
                    action(hit);
                    return LRESULT(0);
                }
                let pending = PANEL.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let panel = guard.as_mut()?;
                    let hit = panel.hit_at(pos.0, pos.1)?;
                    panel.activate(hit)
                });
                arm_animation(hwnd);
                match pending {
                    Some(hit) => action(hit),
                    None => invalidate(),
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
                let mut redraw = false;
                PANEL.with(|cell| {
                    if let Some(panel) = cell.borrow_mut().as_mut() {
                        if panel.page == Page::Settings {
                            panel.scroll_target =
                            (panel.scroll_target - delta * 54.0).clamp(0.0, panel.max_scroll);
                            redraw = true;
                        }
                    }
                });
                if redraw {
                    // The timer may already have stopped; without this the wheel
                    // moves the target but nothing animates towards it.
                    arm_animation(hwnd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let confirm_open = PANEL.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .is_some_and(|p| p.confirm.is_some())
                });
                if confirm_open {
                    if wparam.0 as u32 == 0x1B {
                        PANEL.with(|cell| {
                            if let Some(p) = cell.borrow_mut().as_mut() {
                                p.confirm = None;
                            }
                        });
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                match on_key(wparam.0 as u32) {
                    KeyResult::Redraw => {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    KeyResult::Close => hide(),
                    KeyResult::Ignore => {}
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 {
                    let close_on_blur = state::with(|s| s.settings.close_panel_on_focus_loss);
                    let settled = PANEL.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .map(|p| p.shown_at.elapsed().as_millis() > 250)
                            .unwrap_or(true)
                    });
                    if close_on_blur && settled {
                        hide();
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// While an animation runs, ask Windows for 1 ms timer resolution. Without it
/// a 15 ms timer is delivered lazily (about 10 ms then about 22 ms), which
/// makes even a correctly eased scroll look uneven. Released when it stops.
static FINE_TIMER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn fine_timer(on: bool) {
    use std::sync::atomic::Ordering;
    let was = FINE_TIMER.swap(on, Ordering::Relaxed);
    unsafe {
        if on && !was {
            let _ = windows::Win32::Media::timeBeginPeriod(1);
        } else if !on && was {
            let _ = windows::Win32::Media::timeEndPeriod(1);
        }
    }
}

fn arm_animation(hwnd: HWND) {
    PANEL.with(|cell| {
        if let Some(panel) = cell.borrow_mut().as_mut() {
            panel.last_tick = Instant::now();
        }
    });
    fine_timer(true);
    unsafe {
        SetTimer(Some(hwnd), TIMER_ANIM, 15, None);
    }
}

fn client_point(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = PANEL.with(|c| c.borrow().as_ref().map(|p| p.scale).unwrap_or(1.0));
    (x / scale, y / scale)
}