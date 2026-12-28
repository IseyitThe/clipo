//! clipo setup: one tiny native window that installs or uninstalls the app.
//!
//! The same binary is both programs. clipo-setup-<version>.exe installs,
//! copying itself into the install folder as `uninstall.exe`. When it runs
//! under that name (or with --uninstall) it removes everything instead.
//!
//! Per-user, no admin needed: files go to %LOCALAPPDATA%\Programs\clipo,
//! a Start Menu shortcut is created, and an entry appears in Apps & features
//! pointing at the uninstaller.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IPersistFile,
};
use windows::Win32::System::LibraryLoader::{
    BeginUpdateResourceW, EndUpdateResourceW, GetModuleHandleW, UpdateResourceW,
};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Pictures, FOLDERID_Videos, IShellLinkW, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
    ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::core::{HSTRING, Interface, PCWSTR, w};

const CLIPO_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clipo.exe"));
/// The uninstaller icon that gets written into the copied uninstall.exe.
const UNINSTALL_ICO: &[u8] = include_bytes!("../assets/uninstall.ico");
const VERSION: &str = env!("CLIPO_VERSION");

/// The app's Outfit typeface, so the installer matches clipo's look.
const FONT_REGULAR: &[u8] = include_bytes!("../../assets/fonts/outfit-regular.ttf");
const FONT_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/outfit-semibold.ttf");

const CLASS: PCWSTR = w!("clipo.setup");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\clipo";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

// Dark installer palette.
const SURFACE: u32 = 0x0A0A0A;
const HOVER: u32 = 0x151515;
const BORDER: u32 = 0x2A2A2E;
const RING: u32 = 0x1A1A1C;
const TEXT: u32 = 0xFAFAFA;
const MUTED: u32 = 0xA1A1AA;
const FAINT: u32 = 0x6E6E78;
const ACCENT: u32 = 0xFFFFFF;
const ACCENT_HOVER: u32 = 0xE5E5E5;
const ON_ACCENT: u32 = 0x0A0A0A;
const DANGER: u32 = 0xFF6B6B;

fn trace(msg: &str) {
    if let Ok(path) = std::env::var("CLIPO_SETUP_LOG") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{msg}");
        }
    }
}

const ID_CLOSE: u32 = 1;
const ID_PRIMARY: u32 = 10;
const ID_CANCEL: u32 = 11;
const ID_DONE: u32 = 12;
const ID_CHECK1: u32 = 20;
const ID_CHECK2: u32 = 21;

const TIMER_ANIM: usize = 1;
const MAX_ANIM_ID: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Done,
}

#[derive(Clone, Debug)]
struct ExistingInstall {
    dir: PathBuf,
    version: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallKind {
    Fresh,
    Update,
    Repair,
}

struct State {
    mode: Mode,
    phase: Phase,
    existing: Option<ExistingInstall>,
    scale: f32,
    hover: Option<u32>,
    pressed: Option<u32>,
    // Install options (Start with Windows and launch are on by default).
    cb_windows: bool,
    cb_launch: bool,
    // Uninstall options (both off by default).
    cb_settings: bool,
    cb_shots: bool,
    error: Option<String>,
    hits: Vec<(u32, RECT)>,
    /// Folder to remove after the uninstaller window closes.
    cleanup_dir: Option<PathBuf>,
    dragging: bool,
    drag_mouse: (i32, i32),
    drag_win: (i32, i32),
    // Animation state, in the window's pixels and 0..=1 progress values.
    hover_t: [f32; MAX_ANIM_ID],
    press_t: [f32; MAX_ANIM_ID],
    check_t: [f32; 2],
    page_t: f32,
    done_t: f32,
    open_t: f32,
    close_t: f32,
    closing: bool,
    timer_on: bool,
    last_tick: Instant,
    base_pos: (i32, i32),
    last_y: i32,
    /// The frame before the last one drawn, for the page crossfade.
    last_frame: Vec<u8>,
    snapshot: Option<Vec<u8>>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

thread_local! {
    static FORCE_TR: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn tr() -> bool {
    if let Some(forced) = FORCE_TR.with(|c| c.get()) {
        return forced;
    }
    unsafe { (GetUserDefaultUILanguage() & 0x3FF) == 0x1F }
}

/// Pick English or Turkish.
fn t(en: &str, tr_text: &str) -> String {
    if tr() { tr_text.to_string() } else { en.to_string() }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    // Silent mode used by the app's self-updater: refresh only the
    // uninstaller copy and its Apps & features entry, then exit.
    if args.iter().any(|a| a == "--update-uninstaller") {
        std::process::exit(if update_uninstaller_only() { 0 } else { 1 });
    }
    // Optional override for screenshots and testing: --lang en | --lang tr.
    if let Some(lang) = args.iter().position(|a| a == "--lang").and_then(|i| args.get(i + 1)) {
        FORCE_TR.with(|c| c.set(Some(lang.eq_ignore_ascii_case("tr"))));
    }
    let exe_name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default();
    let mode = if args.iter().any(|a| a == "--uninstall") || exe_name.contains("uninstall") {
        Mode::Uninstall
    } else {
        Mode::Install
    };
    let scale = unsafe { GetDpiForSystem() as f32 / 96.0 };
    let (w, h) = match mode {
        Mode::Install => ((460.0 * scale).round() as i32, (352.0 * scale).round() as i32),
        Mode::Uninstall => ((460.0 * scale).round() as i32, (334.0 * scale).round() as i32),
    };

    unsafe {
        let _ = timeBeginPeriod(1);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sw - w) / 2).max(0);
        let y = ((sh - h) / 2).max(0);
        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };
        // Icon resource 1, embedded from the app's artwork.
        let icon = LoadIconW(Some(hinstance.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        register_fonts();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let title = match mode {
            Mode::Install => HSTRING::from("clipo setup"),
            Mode::Uninstall => HSTRING::from("clipo uninstall"),
        };
        let hwnd = match CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_LAYERED,
            CLASS,
            &title,
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(_) => return,
        };

        if !icon.is_invalid() {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }

        // Dark frame and rounded corners where the OS supports them.
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            4,
        );
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            std::mem::size_of::<windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE>()
                as u32,
        );

        let existing = match mode {
            Mode::Install => existing_install(),
            Mode::Uninstall => None,
        };
        if let Some(found) = &existing {
            trace(&format!(
                "existing install: dir={} version={}",
                found.dir.display(),
                found.version.as_deref().unwrap_or("unknown")
            ));
        }
        let initial_windows = if existing.is_some() {
            reg_value_exists(RUN_KEY, "clipo")
        } else {
            true
        };
        STATE.with(|cell| {
            *cell.borrow_mut() = Some(State {
                mode,
                phase: Phase::Ready,
                existing,
                scale,
                hover: None,
                pressed: None,
                cb_windows: initial_windows,
                cb_launch: true,
                cb_settings: false,
                cb_shots: false,
                error: None,
                hits: Vec::new(),
                cleanup_dir: None,
                dragging: false,
                drag_mouse: (0, 0),
                drag_win: (0, 0),
                hover_t: [0.0; MAX_ANIM_ID],
                press_t: [0.0; MAX_ANIM_ID],
                check_t: [1.0, 1.0],
                page_t: 1.0,
                done_t: 1.0,
                open_t: 0.0,
                close_t: 0.0,
                closing: false,
                timer_on: false,
                last_tick: Instant::now(),
                base_pos: (x, y),
                last_y: y,
                last_frame: Vec::new(),
                snapshot: None,
            });
        });

        // Start transparent and slightly lower, then fade and slide in.
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        let start_y = y + px(scale, 12.0);
        let _ = SetWindowPos(hwnd, None, x, start_y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.last_y = start_y;
            }
        });
        // Initial checkbox values reflect the defaults (both on in Install,
        // both off in Uninstall).
        STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.check_t = match st.mode {
                    Mode::Install => [1.0, 1.0],
                    Mode::Uninstall => [0.0, 0.0],
                };
            }
        });

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
        arm_timer(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = timeEndPeriod(1);
    }
}

// ---------------------------------------------------------------------------
// Paths and system helpers
// ---------------------------------------------------------------------------

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn app_data() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn install_dir() -> PathBuf {
    local_app_data().join("Programs").join("clipo")
}

fn current_install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .filter(|p| p.join("clipo.exe").exists())
        .unwrap_or_else(install_dir)
}

/// Find an existing clipo installation from the Apps & features entry or
/// the files left in a previous install folder.
fn existing_install() -> Option<ExistingInstall> {
    let default_dir = install_dir();
    let registered = reg_key_exists(UNINSTALL_KEY);
    let located = reg_get_string(UNINSTALL_KEY, "InstallLocation")
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("clipo.exe").exists());
    let default_exe = default_dir.join("clipo.exe").exists();
    if !registered && !default_exe && located.is_none() {
        return None;
    }
    let dir = located
        .or_else(|| default_exe.then_some(default_dir))
        .unwrap_or_else(install_dir);
    let version = reg_get_string(UNINSTALL_KEY, "DisplayVersion")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    Some(ExistingInstall { dir, version })
}

fn target_dir(st: &State) -> PathBuf {
    st.existing
        .as_ref()
        .map(|e| e.dir.clone())
        .unwrap_or_else(install_dir)
}

fn install_kind(st: &State) -> InstallKind {
    install_kind_for(st.existing.as_ref())
}

fn install_kind_for(existing: Option<&ExistingInstall>) -> InstallKind {
    match existing {
        None => InstallKind::Fresh,
        Some(found) if found.version.as_deref() == Some(VERSION) => InstallKind::Repair,
        Some(_) => InstallKind::Update,
    }
}

fn start_menu_shortcut() -> PathBuf {
    app_data()
        .join(r"Microsoft\Windows\Start Menu\Programs")
        .join("clipo.lnk")
}

fn settings_dir() -> PathBuf {
    app_data().join("clipo")
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = path.to_string().ok()?;
        CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
        Some(PathBuf::from(text))
    }
}

fn default_screenshots_dir() -> PathBuf {
    known_folder(&FOLDERID_Pictures)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("Pictures"))
        })
        .unwrap_or_default()
        .join("clipo")
}

fn default_videos_dir() -> PathBuf {
    known_folder(&FOLDERID_Videos)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("Videos"))
        })
        .unwrap_or_default()
        .join("clipo")
}

/// Ask a running clipo to quit through its controller window and wait a bit.
fn close_running_clipo() {
    unsafe {
        let mut found = false;
        if let Ok(h) = FindWindowW(w!("clipo.controller"), None) {
            if !h.is_invalid() {
                found = true;
                let _ = PostMessageW(Some(h), 0x8001, WPARAM(5), LPARAM(0));
            }
        }
        if found {
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(50));
                match FindWindowW(w!("clipo.controller"), None) {
                    Ok(h) if !h.is_invalid() => continue,
                    _ => break,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

fn wide_z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(|u| u.to_le_bytes())
        .collect()
}

fn reg_set_string(subkey: &str, name: &str, data: &str) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        let res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &sub,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if res != ERROR_SUCCESS {
            return;
        }
        let name = HSTRING::from(name);
        let bytes = wide_z(data);
        let _ = RegSetValueExW(hkey, &name, None, REG_SZ, Some(&bytes));
        let _ = RegCloseKey(hkey);
    }
}

fn reg_set_dword(subkey: &str, name: &str, data: u32) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        let res = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &sub,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if res != ERROR_SUCCESS {
            return;
        }
        let name = HSTRING::from(name);
        let bytes = data.to_le_bytes();
        let _ = RegSetValueExW(hkey, &name, None, REG_DWORD, Some(&bytes));
        let _ = RegCloseKey(hkey);
    }
}

fn reg_get_string(subkey: &str, name: &str) -> Option<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        if RegOpenKeyExW(HKEY_CURRENT_USER, &sub, Some(0), KEY_QUERY_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let name = HSTRING::from(name);
        let mut ty = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        if RegQueryValueExW(hkey, &name, None, Some(&mut ty), None, Some(&mut size))
            != ERROR_SUCCESS
            || size < 2
        {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut bytes = vec![0u8; size as usize];
        let res = RegQueryValueExW(
            hkey,
            &name,
            None,
            Some(&mut ty),
            Some(bytes.as_mut_ptr()),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if res != ERROR_SUCCESS || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
            return None;
        }
        let chars: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
        String::from_utf16(&chars[..end]).ok()
    }
}

fn reg_key_exists(subkey: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        let res = RegOpenKeyExW(HKEY_CURRENT_USER, &sub, Some(0), KEY_QUERY_VALUE, &mut hkey);
        if res == ERROR_SUCCESS {
            let _ = RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

fn reg_value_exists(subkey: &str, name: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        if RegOpenKeyExW(HKEY_CURRENT_USER, &sub, Some(0), KEY_QUERY_VALUE, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let name = HSTRING::from(name);
        let res = RegQueryValueExW(hkey, &name, None, None, None, None);
        let _ = RegCloseKey(hkey);
        res == ERROR_SUCCESS
    }
}

fn reg_delete_tree(subkey: &str) {
    unsafe {
        let sub = HSTRING::from(subkey);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &sub);
    }
}

fn reg_delete_value(subkey: &str, name: &str) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = HSTRING::from(subkey);
        let res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &sub,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        );
        if res == ERROR_SUCCESS {
            let name = HSTRING::from(name);
            let _ = RegDeleteValueW(hkey, &name);
            let _ = RegCloseKey(hkey);
        }
    }
}

// ---------------------------------------------------------------------------
// Shortcut
// ---------------------------------------------------------------------------

fn create_shortcut(lnk: &Path, target: &Path, workdir: &Path) -> bool {
    unsafe {
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let target_s = HSTRING::from(target.to_string_lossy().to_string());
        if link.SetPath(&target_s).is_err() {
            return false;
        }
        let dir_s = HSTRING::from(workdir.to_string_lossy().to_string());
        let _ = link.SetWorkingDirectory(&dir_s);
        let desc = HSTRING::from("clipo");
        let _ = link.SetDescription(&desc);
        // Icon path and index are separate arguments; putting ",0" in the
        // path makes Windows fail to find the file and draw a blank icon.
        let icon = HSTRING::from(target.to_string_lossy().to_string());
        let _ = link.SetIconLocation(&icon, 0);
        let Ok(file) = link.cast::<IPersistFile>() else {
            return false;
        };
        if let Some(parent) = lnk.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let lnk_s = HSTRING::from(lnk.to_string_lossy().to_string());
        file.Save(&lnk_s, true).is_ok()
    }
}

// ---------------------------------------------------------------------------
// Install / uninstall actions
// ---------------------------------------------------------------------------

fn do_install(st: &State) -> Result<(), String> {
    let dir = target_dir(st);
    trace(&format!(
        "install action: {} -> {}",
        match install_kind(st) {
            InstallKind::Fresh => "fresh",
            InstallKind::Update => "update",
            InstallKind::Repair => "repair",
        },
        dir.display()
    ));
    close_running_clipo();
    std::fs::create_dir_all(&dir).map_err(|e| {
        t(
            &format!("Could not create the install folder: {e}"),
            &format!("Kurulum klasörü oluşturulamadı: {e}"),
        )
    })?;
    let exe = dir.join("clipo.exe");
    if std::fs::write(&exe, CLIPO_EXE).is_err() {
        // A still-running copy can keep the file locked; move it aside first.
        let old = dir.join("clipo.exe.old");
        let _ = std::fs::remove_file(&old);
        if std::fs::rename(&exe, &old).is_ok() {
            std::fs::write(&exe, CLIPO_EXE).map_err(|e| {
                t(
                    &format!("Could not write clipo.exe: {e}"),
                    &format!("clipo.exe yazılamadı: {e}"),
                )
            })?;
        } else {
            return Err(t(
                "Could not write clipo.exe. Close clipo and try again.",
                "clipo.exe yazılamadı. clipo'yu kapatıp tekrar dene.",
            ));
        }
    }
    let _ = std::fs::remove_file(dir.join("clipo.exe.old"));
    let _ = std::fs::remove_file(dir.join("clipo.exe.new"));
    let _ = std::fs::remove_file(dir.join("uninstall.exe.old"));
    let _ = std::fs::remove_file(dir.join("uninstall.exe.new"));

    let uninstall = dir.join("uninstall.exe");
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::copy(&current, &uninstall).map_err(|e| {
        t(
            &format!("Could not write the uninstaller: {e}"),
            &format!("Kaldırıcı yazılamadı: {e}"),
        )
    })?;
    // Give the copied uninstaller its own bin icon.
    if !replace_icon_resource(&uninstall) {
        trace("could not patch the uninstaller icon");
    }

    if !create_shortcut(&start_menu_shortcut(), &exe, &dir) {
        return Err(t(
            "Could not create the Start Menu shortcut.",
            "Başlat menüsü kısayolu oluşturulamadı.",
        ));
    }

    reg_set_string(UNINSTALL_KEY, "DisplayName", "clipo");
    reg_set_string(UNINSTALL_KEY, "DisplayVersion", VERSION);
    reg_set_string(UNINSTALL_KEY, "Publisher", "Alper");
    reg_set_string(UNINSTALL_KEY, "InstallLocation", &dir.to_string_lossy());
    reg_set_string(UNINSTALL_KEY, "DisplayIcon", &format!("{},0", exe.display()));
    reg_set_string(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{}\"", uninstall.display()),
    );
    reg_set_dword(UNINSTALL_KEY, "NoModify", 1);
    reg_set_dword(UNINSTALL_KEY, "NoRepair", 1);
    reg_set_dword(
        UNINSTALL_KEY,
        "EstimatedSize",
        ((CLIPO_EXE.len() as u64) / 1024).max(1) as u32,
    );

    if st.cb_windows {
        reg_set_string(RUN_KEY, "clipo", &format!("\"{}\"", exe.display()));
    } else {
        reg_delete_value(RUN_KEY, "clipo");
    }

    if st.cb_launch {
        launch_clipo(&exe);
    }
    Ok(())
}

fn launch_clipo(exe: &Path) {
    if is_elevated() {
        if let Err(error) = std::process::Command::new("explorer.exe")
            .arg(exe)
            .spawn()
        {
            trace(&format!("launch through explorer failed: {error:?}"));
        }
        return;
    }
    if let Err(error) = std::process::Command::new(exe).spawn() {
        trace(&format!("launch clipo failed: {error:?}"));
    }
}

fn is_elevated() -> bool {
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

fn do_uninstall(st: &State) -> Result<(), String> {
    let dir = current_install_dir();
    close_running_clipo();

    // Read the screenshot settings before the settings folder may be deleted.
    let cfg_file = settings_dir().join("settings.json");
    let cfg_text = std::fs::read_to_string(&cfg_file).unwrap_or_default();
    let pattern = json_string(&cfg_text, "filename_pattern")
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "clipo_{date}_{time}".to_string());
    let save_dir = json_string(&cfg_text, "save_dir").unwrap_or_default();
    let shots_dir = if save_dir.trim().is_empty() {
        default_screenshots_dir()
    } else {
        PathBuf::from(save_dir.trim())
    };

    let _ = std::fs::remove_file(start_menu_shortcut());
    reg_delete_tree(UNINSTALL_KEY);
    reg_delete_value(RUN_KEY, "clipo");

    if st.cb_shots {
        delete_clipo_files(
            &shots_dir,
            &pattern,
            &["png", "jpg", "jpeg"],
            Some(&default_screenshots_dir()),
        );
        delete_clipo_files(
            &default_videos_dir(),
            &pattern,
            &["mp4"],
            Some(&default_videos_dir()),
        );
    }
    if st.cb_settings {
        let sd = settings_dir();
        if sd.exists() {
            let _ = std::fs::remove_dir_all(&sd);
        }
    }

    // Remove the app files; the running uninstall.exe goes with its folder.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Ok(())
}

/// Delete saved captures that match the app's naming pattern and extension.
fn delete_clipo_files(dir: &Path, pattern: &str, extensions: &[&str], default_dir: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext = ext.to_ascii_lowercase();
        if !extensions.iter().any(|allowed| *allowed == ext) {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem_matches(pattern, stem) {
            let _ = std::fs::remove_file(&path);
        }
    }
    // Only remove the folder itself when it is clipo's own default folder and
    // it is now empty.
    if default_dir.is_some_and(|d| d == dir) {
        let _ = std::fs::remove_dir(dir);
    }
}

/// Copy this setup binary beside the installed app as `uninstall.exe`, give
/// it the bin icon and refresh the Apps & features version. Used by the
/// app's silent updater so the uninstaller matches the new version.
fn update_uninstaller_only() -> bool {
    let dir = existing_install()
        .map(|found| found.dir)
        .unwrap_or_else(install_dir);
    let exe = dir.join("clipo.exe");
    if !exe.exists() {
        return false;
    }
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    let uninstall = dir.join("uninstall.exe");
    let temp = dir.join("uninstall.exe.new");
    let _ = std::fs::remove_file(&temp);
    if std::fs::copy(&current, &temp).is_err() {
        return false;
    }
    if !replace_icon_resource(&temp) {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    if std::fs::rename(&temp, &uninstall).is_err() {
        let old = dir.join("uninstall.exe.old");
        let _ = std::fs::remove_file(&old);
        if std::fs::rename(&uninstall, &old).is_err() {
            let _ = std::fs::remove_file(&temp);
            return false;
        }
        if std::fs::rename(&temp, &uninstall).is_err() {
            let _ = std::fs::rename(&old, &uninstall);
            let _ = std::fs::remove_file(&temp);
            return false;
        }
        let _ = std::fs::remove_file(&old);
    }
    reg_set_string(UNINSTALL_KEY, "DisplayName", "clipo");
    reg_set_string(UNINSTALL_KEY, "DisplayVersion", VERSION);
    reg_set_string(UNINSTALL_KEY, "Publisher", "Alper");
    reg_set_string(UNINSTALL_KEY, "InstallLocation", &dir.to_string_lossy());
    reg_set_string(UNINSTALL_KEY, "DisplayIcon", &format!("{},0", exe.display()));
    reg_set_string(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{}\"", uninstall.display()),
    );
    reg_set_dword(UNINSTALL_KEY, "NoModify", 1);
    reg_set_dword(UNINSTALL_KEY, "NoRepair", 1);
    reg_set_dword(
        UNINSTALL_KEY,
        "EstimatedSize",
        ((CLIPO_EXE.len() as u64) / 1024).max(1) as u32,
    );
    true
}

/// Match a file stem against the name pattern: `{date}`, `{time}` and
/// `{datetime}` stand for digits and separators.
fn stem_matches(pattern: &str, stem: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = stem.chars().collect();
    matches_at(&p, &s)
}

fn matches_at(pattern: &[char], stem: &[char]) -> bool {
    if pattern.is_empty() {
        return stem.is_empty();
    }
    let head: String = pattern.iter().take(10).collect();
    for (token, shape) in [
        ("{datetime}", "dddd-dd-dd_dd-dd-dd"),
        ("{date}", "dddd-dd-dd"),
        ("{time}", "dd-dd-dd"),
    ] {
        if head.starts_with(token) {
            let need = shape.chars().count();
            if stem.len() < need {
                return false;
            }
            for (want, got) in shape.chars().zip(stem.iter().take(need)) {
                let ok = if want == 'd' {
                    got.is_ascii_digit()
                } else {
                    *got == want
                };
                if !ok {
                    return false;
                }
            }
            return matches_at(&pattern[token.chars().count()..], &stem[need..]);
        }
    }
    if stem.first() == pattern.first() {
        matches_at(&pattern[1..], &stem[1..])
    } else {
        false
    }
}

/// Pull a plain JSON string value out of settings.json without a JSON parser.
fn json_string(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let i = text.find(&needle)?;
    let rest = &text[i + needle.len()..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('u') => {
                    for _ in 0..4 {
                        let _ = chars.next();
                    }
                    out.push(' ');
                }
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    Some(out)
}

/// Rewrite icon group 1 in an exe with the uninstaller artwork.
fn replace_icon_resource(path: &Path) -> bool {
    const RT_ICON_TYPE: u32 = 3;
    const RT_GROUP_ICON_TYPE: u32 = 14;
    let data = UNINSTALL_ICO;
    let le16 = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let le32 = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    if data.len() < 6 || le16(0) != 0 || le16(2) != 1 {
        return false;
    }
    let count = le16(4) as usize;
    if count == 0 || data.len() < 6 + count * 16 {
        return false;
    }
    let base = 100u16;
    let mut icons: Vec<(u16, &[u8])> = Vec::with_capacity(count);
    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&data[..6]);
    for i in 0..count {
        let e = 6 + i * 16;
        let size = le32(e + 8);
        let offset = le32(e + 12) as usize;
        if offset + size as usize > data.len() || size == 0 {
            return false;
        }
        let id = base + i as u16;
        let w = data[e];
        let h = data[e + 1];
        let colors = data[e + 2];
        let reserved = data[e + 3];
        let planes = &data[e + 4..e + 6];
        let bits = &data[e + 6..e + 8];
        // A group entry is 14 bytes: the 8 common ones, then size and id.
        group.extend_from_slice(&[w, h, colors, reserved]);
        group.extend_from_slice(planes);
        group.extend_from_slice(bits);
        group.extend_from_slice(&size.to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
        icons.push((id, &data[offset..offset + size as usize]));
    }
    unsafe {
        let wide = HSTRING::from(path.to_string_lossy().to_string());
        let Ok(update) = BeginUpdateResourceW(&wide, false) else {
            return false;
        };
        let string_type = |id: u32| PCWSTR(id as usize as *const u16);
        for (id, bytes) in &icons {
            if UpdateResourceW(
                update,
                string_type(RT_ICON_TYPE),
                string_type(*id as u32),
                0x0409,
                Some(bytes.as_ptr() as *const core::ffi::c_void),
                bytes.len() as u32,
            )
            .is_err()
            {
                let _ = EndUpdateResourceW(update, true);
                return false;
            }
        }
        if UpdateResourceW(
            update,
            string_type(RT_GROUP_ICON_TYPE),
            string_type(1),
            0x0409,
            Some(group.as_ptr() as *const core::ffi::c_void),
            group.len() as u32,
        )
        .is_err()
        {
            let _ = EndUpdateResourceW(update, true);
            return false;
        }
        EndUpdateResourceW(update, false).is_ok()
    }
}

/// Remove the install folder after this process exits, via a hidden cmd.
fn schedule_dir_cleanup(dir: &Path) {
    let cmdline = format!(
        "/C ping -n 2 127.0.0.1 >nul & rmdir /s /q \"{}\"",
        dir.display()
    );
    let _ = std::process::Command::new("cmd.exe")
        .raw_arg(cmdline)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

// ---------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------

fn rgb(color: u32) -> (f32, f32, f32) {
    (
        ((color >> 16) & 0xFF) as f32,
        ((color >> 8) & 0xFF) as f32,
        (color & 0xFF) as f32,
    )
}

fn blend_px(buf: &mut [u8], offset: usize, color: u32, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let a = alpha.min(1.0);
    let (r, g, b) = rgb(color);
    let px = &mut buf[offset..offset + 4];
    px[0] = (px[0] as f32 + (b - px[0] as f32) * a) as u8;
    px[1] = (px[1] as f32 + (g - px[1] as f32) * a) as u8;
    px[2] = (px[2] as f32 + (r - px[2] as f32) * a) as u8;
}

/// Anti-aliased rounded rectangle, blended into the BGRA buffer.
fn fill_round(buf: &mut [u8], ww: i32, hh: i32, rect: RECT, radius: f32, color: u32) {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    if radius < 0.5 {
        let l = rect.left.max(0);
        let t = rect.top.max(0);
        let r = rect.right.min(ww);
        let b = rect.bottom.min(hh);
        for y in t..b {
            for x in l..r {
                blend_px(buf, ((y * ww + x) * 4) as usize, color, 1.0);
            }
        }
        return;
    }
    let x0 = (rect.left - 1).max(0);
    let y0 = (rect.top - 1).max(0);
    let x1 = (rect.right + 1).min(ww);
    let y1 = (rect.bottom + 1).min(hh);
    let left = rect.left as f32;
    let top = rect.top as f32;
    let right = rect.right as f32;
    let bottom = rect.bottom as f32;
    let rad = radius
        .min((right - left) * 0.5)
        .min((bottom - top) * 0.5)
        .max(0.0);
    if rad < 0.5 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let cx = px.clamp(left + rad, right - rad);
            let cy = py.clamp(top + rad, bottom - rad);
            let dx = px - cx;
            let dy = py - cy;
            let d = (dx * dx + dy * dy).sqrt() - rad;
            // Inside the flat middle: clamp() returned px/py so d = -rad; that
            // only means "fully inside" when rad is used as the distance.
            let cov = if px >= left + rad
                && px <= right - rad
                && py >= top + rad
                && py <= bottom - rad
            {
                1.0
            } else {
                (0.5 - d).clamp(0.0, 1.0)
            };
            if cov > 0.0 {
                blend_px(buf, ((y * ww + x) * 4) as usize, color, cov);
            }
        }
    }
}

/// Filled rounded card with a 1px rim.
fn draw_card(buf: &mut [u8], ww: i32, hh: i32, rect: RECT, radius: f32, fill: u32) {
    fill_round(buf, ww, hh, rect, radius, RING);
    let inner = RECT {
        left: rect.left + 1,
        top: rect.top + 1,
        right: rect.right - 1,
        bottom: rect.bottom - 1,
    };
    fill_round(buf, ww, hh, inner, (radius - 1.0).max(0.0), fill);
}

/// Anti-aliased thick line.
fn line_aa(
    buf: &mut [u8],
    ww: i32,
    hh: i32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: u32,
) {
    let half = thickness * 0.5;
    let grow = half + 1.0;
    let l = ((x0.min(x1)) - grow).floor() as i32;
    let t = ((y0.min(y1)) - grow).floor() as i32;
    let r = ((x0.max(x1)) + grow).ceil() as i32;
    let b = ((y0.max(y1)) + grow).ceil() as i32;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = dx * dx + dy * dy;
    for y in t.max(0)..b.min(hh) {
        for x in l.max(0)..r.min(ww) {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let tt = if len2 > 0.0 {
                (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = x0 + dx * tt;
            let cy = y0 + dy * tt;
            let d = ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt();
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, ((y * ww + x) * 4) as usize, color, cov);
            }
        }
    }
}

/// Register the embedded Outfit weights for GDI, process-wide.
fn register_fonts() {
    for font in [FONT_REGULAR, FONT_SEMIBOLD] {
        let mut count = 0u32;
        unsafe {
            let _ = AddFontMemResourceEx(
                font.as_ptr() as *const core::ffi::c_void,
                font.len() as u32,
                None,
                &mut count,
            );
        }
    }
}

unsafe fn make_font(px: i32, bold: bool) -> HFONT {
    unsafe {
        let mut lf = LOGFONTW::default();
        lf.lfHeight = -px.max(8);
        lf.lfWeight = if bold { 600 } else { 400 };
        lf.lfCharSet = DEFAULT_CHARSET;
        // ClearType on an opaque DIB gives the crisp look Windows users
        // expect; grayscale antialiasing looked soft and uneven.
        lf.lfQuality = CLEARTYPE_QUALITY;
        lf.lfPitchAndFamily = (DEFAULT_PITCH.0 | VARIABLE_PITCH.0) as u8;
        let name: Vec<u16> = "Outfit".encode_utf16().collect();
        lf.lfFaceName[..name.len()].copy_from_slice(&name);
        CreateFontIndirectW(&lf)
    }
}

fn colorref(color: u32) -> COLORREF {
    let r = (color >> 16) & 0xFF;
    let g = (color >> 8) & 0xFF;
    let b = color & 0xFF;
    COLORREF(r | (g << 8) | (b << 16))
}

unsafe fn draw_text(
    dc: HDC,
    text: &str,
    rect: RECT,
    font: HFONT,
    color: u32,
    flags: DRAW_TEXT_FORMAT,
) {
    unsafe {
        if text.is_empty() {
            return;
        }
        let old = SelectObject(dc, font.into());
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, colorref(color));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut r = rect;
        let _ = DrawTextW(dc, &mut wide, &mut r, flags);
        let _ = SelectObject(dc, old);
    }
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.70158_f32;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |shift: u32| -> u32 {
        let x = ((a >> shift) & 0xFF) as f32;
        let y = ((b >> shift) & 0xFF) as f32;
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

fn scale_rect(r: RECT, factor: f32) -> RECT {
    let cx = (r.left + r.right) as f32 / 2.0;
    let cy = (r.top + r.bottom) as f32 / 2.0;
    let hw = (r.right - r.left) as f32 * factor / 2.0;
    let hh = (r.bottom - r.top) as f32 * factor / 2.0;
    RECT {
        left: (cx - hw).round() as i32,
        top: (cy - hh).round() as i32,
        right: (cx + hw).round() as i32,
        bottom: (cy + hh).round() as i32,
    }
}

fn arm_timer(hwnd: HWND) {
    let started = STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            if st.timer_on {
                return false;
            }
            st.timer_on = true;
            st.last_tick = Instant::now();
            true
        } else {
            false
        }
    });
    if started {
        unsafe {
            SetTimer(Some(hwnd), TIMER_ANIM, 10, None);
        }
    }
}

fn begin_close(hwnd: HWND) {
    let started = STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            if st.closing {
                return false;
            }
            st.closing = true;
            st.close_t = 0.0;
            st.dragging = false;
            st.hover = None;
            true
        } else {
            false
        }
    });
    if started {
        arm_timer(hwnd);
    }
}

/// Advance every eased value by one timer tick and move/fade the window.
fn tick(hwnd: HWND) {
    let mut destroy = false;
    let mut stop = false;
    STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(st) = guard.as_mut() else { return };
        let now = Instant::now();
        let dt = (now - st.last_tick).as_secs_f32().clamp(0.001, 0.05);
        st.last_tick = now;
        // Exponential approach: fast at first, settling smoothly.
        let k = (dt * 16.0).min(1.0);
        let mut moving = false;
        for i in 0..MAX_ANIM_ID {
            let h_target = if st.hover == Some(i as u32) { 1.0 } else { 0.0 };
            st.hover_t[i] += (h_target - st.hover_t[i]) * k;
            if (st.hover_t[i] - h_target).abs() < 0.003 {
                st.hover_t[i] = h_target;
            } else {
                moving = true;
            }
            let p_target = if st.pressed == Some(i as u32) { 1.0 } else { 0.0 };
            st.press_t[i] += (p_target - st.press_t[i]) * (dt * 22.0).min(1.0);
            if (st.press_t[i] - p_target).abs() < 0.003 {
                st.press_t[i] = p_target;
            } else {
                moving = true;
            }
        }
        let (c1, c2) = check_targets(st);
        for (idx, target) in [c1, c2].into_iter().enumerate() {
            st.check_t[idx] += (target - st.check_t[idx]) * (dt * 14.0).min(1.0);
            if (st.check_t[idx] - target).abs() < 0.003 {
                st.check_t[idx] = target;
            } else {
                moving = true;
            }
        }
        if st.page_t < 1.0 {
            st.page_t = (st.page_t + dt / 0.24).min(1.0);
            if st.page_t >= 1.0 {
                st.snapshot = None;
            } else {
                moving = true;
            }
        }
        if st.done_t < 1.0 {
            st.done_t = (st.done_t + dt / 0.42).min(1.0);
            if st.done_t < 1.0 {
                moving = true;
            }
        }
        if st.closing {
            st.close_t = (st.close_t + dt / 0.13).min(1.0);
            if st.close_t >= 1.0 {
                destroy = true;
            } else {
                moving = true;
            }
        } else if st.open_t < 1.0 {
            st.open_t = (st.open_t + dt / 0.18).min(1.0);
            if st.open_t < 1.0 {
                moving = true;
            }
        }
        if !destroy {
            let alpha = if st.closing {
                (1.0 - ease_out(st.close_t)) * 255.0
            } else {
                ease_out(st.open_t) * 255.0
            } as u8;
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
            }
            let slide = if st.closing {
                ease_out(st.close_t) * px(st.scale, 8.0) as f32
            } else {
                (1.0 - ease_out(st.open_t)) * px(st.scale, 12.0) as f32
            };
            let ny = st.base_pos.1 + slide.round() as i32;
            if ny != st.last_y {
                st.last_y = ny;
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        st.base_pos.0,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
        if destroy || !moving {
            stop = true;
        }
        st.timer_on = !destroy && !stop;
    });
    if destroy {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            let _ = DestroyWindow(hwnd);
        }
        return;
    }
    if stop {
        STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.timer_on = false;
            }
        });
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
        }
        invalidate(hwnd);
        return;
    }
    invalidate(hwnd);
}

fn check_targets(st: &State) -> (f32, f32) {
    match st.mode {
        Mode::Install => (
            if st.cb_windows { 1.0 } else { 0.0 },
            if st.cb_launch { 1.0 } else { 0.0 },
        ),
        Mode::Uninstall => (
            if st.cb_settings { 1.0 } else { 0.0 },
            if st.cb_shots { 1.0 } else { 0.0 },
        ),
    }
}

fn px(scale: f32, v: f32) -> i32 {
    (v * scale).round() as i32
}

fn rect(scale: f32, x: f32, y: f32, w: f32, h: f32) -> RECT {
    RECT {
        left: px(scale, x),
        top: px(scale, y),
        right: px(scale, x + w),
        bottom: px(scale, y + h),
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

struct Fonts {
    title: HFONT,
    sub: HFONT,
    body: HFONT,
    small: HFONT,
    btn: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [self.title, self.sub, self.body, self.small, self.btn] {
                if !f.is_invalid() {
                    let _ = DeleteObject(f.into());
                }
            }
        }
    }
}

fn paint_window(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_ok() {
            let w = rc.right;
            let h = rc.bottom;
            let mem = CreateCompatibleDC(Some(hdc));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                if !bits.is_null() {
                    let old = SelectObject(mem, bmp.into());
                    let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
                    for p in buf.chunks_exact_mut(4) {
                        p[0] = 0;
                        p[1] = 0;
                        p[2] = 0;
                        p[3] = 255;
                    }
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            draw(st, mem, buf, w, h);
                            st.last_frame.clear();
                            st.last_frame.extend_from_slice(buf);
                        }
                    });
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
                    let _ = SelectObject(mem, old);
                }
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(mem);
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

fn draw(st: &mut State, dc: HDC, buf: &mut [u8], w: i32, h: i32) {
    let s = st.scale;
    let fonts = unsafe {
        Fonts {
            title: make_font(px(s, 21.0), true),
            sub: make_font(px(s, 11.5), false),
            body: make_font(px(s, 12.5), false),
            small: make_font(px(s, 10.5), false),
            btn: make_font(px(s, 12.5), true),
        }
    };
    st.hits.clear();
    let width_dip = 460.0;

    // Title row and close X (all phases share these).
    let kind = install_kind(st);
    let title = match (st.mode, st.phase) {
        (Mode::Install, Phase::Ready) => match kind {
            InstallKind::Fresh => t("Install clipo", "clipo'yu kur"),
            InstallKind::Update => t("Update clipo", "clipo'yu güncelle"),
            InstallKind::Repair => t("Repair clipo", "clipo'yu onar"),
        },
        (Mode::Install, Phase::Done) => match kind {
            InstallKind::Fresh => t("clipo is installed", "clipo kuruldu"),
            InstallKind::Update => t("clipo is updated", "clipo güncellendi"),
            InstallKind::Repair => t("clipo is repaired", "clipo onarıldı"),
        },
        (Mode::Uninstall, Phase::Ready) => t("Uninstall clipo", "clipo'yu kaldır"),
        (Mode::Uninstall, Phase::Done) => t("clipo was uninstalled", "clipo kaldırıldı"),
    };
    unsafe {
        draw_text(
            dc,
            &title,
            rect(s, 28.0, 22.0, width_dip - 100.0, 34.0),
            fonts.title,
            TEXT,
            DT_LEFT | DT_TOP | DT_SINGLELINE,
        );
    }
    let x_rect = rect(s, width_dip - 28.0 - 28.0, 22.0, 28.0, 28.0);
    {
        let inset = px(s, 8.0);
        let col = mix(FAINT, TEXT, st.hover_t[ID_CLOSE as usize]);
        line_aa(
            buf,
            w,
            h,
            (x_rect.left + inset) as f32,
            (x_rect.top + inset) as f32,
            (x_rect.right - inset) as f32,
            (x_rect.bottom - inset) as f32,
            px(s, 1.7) as f32,
            col,
        );
        line_aa(
            buf,
            w,
            h,
            (x_rect.right - inset) as f32,
            (x_rect.top + inset) as f32,
            (x_rect.left + inset) as f32,
            (x_rect.bottom - inset) as f32,
            px(s, 1.7) as f32,
            col,
        );
    }
    st.hits.push((ID_CLOSE, x_rect));

    match st.phase {
        Phase::Ready => match st.mode {
            Mode::Install => draw_install_ready(st, dc, buf, w, h, &fonts),
            Mode::Uninstall => draw_uninstall_ready(st, dc, buf, w, h, &fonts),
        },
        Phase::Done => draw_done(st, dc, buf, w, h, &fonts),
    }

    // Crossfade from the page being left to the new one.
    if st.page_t < 1.0 {
        if let Some(old) = &st.snapshot {
            if old.len() == buf.len() {
                let e = ease_out(st.page_t);
                for i in (0..buf.len()).step_by(4) {
                    for c in 0..3 {
                        buf[i + c] =
                            (old[i + c] as f32 * (1.0 - e) + buf[i + c] as f32 * e) as u8;
                    }
                }
            }
        }
    }
}

fn draw_install_ready(st: &mut State, dc: HDC, buf: &mut [u8], w: i32, h: i32, f: &Fonts) {
    let s = st.scale;
    let width_dip = 460.0;
    let kind = install_kind(st);
    let sub = match kind {
        InstallKind::Fresh => t(&format!("Version {VERSION}"), &format!("Sürüm {VERSION}")),
        InstallKind::Repair => t(
            &format!(
                "Version {VERSION} is already installed. This repairs it and keeps your settings."
            ),
            &format!(
                "{VERSION} sürümü zaten kurulu. Bu, kurulumu onarır ve ayarlarını korur."
            ),
        ),
        InstallKind::Update => match st.existing.as_ref().and_then(|e| e.version.as_deref()) {
            Some(installed) => t(
                &format!(
                    "Version {installed} is installed. This updates it to {VERSION} and keeps your settings."
                ),
                &format!(
                    "{installed} sürümü kurulu. Bu, clipo'yu {VERSION} sürümüne günceller ve ayarlarını korur."
                ),
            ),
            None => t(
                &format!(
                    "An existing installation was found. This updates it to {VERSION} and keeps your settings."
                ),
                &format!(
                    "Mevcut bir kurulum bulundu. Bu, kurulumu {VERSION} sürümüne günceller ve ayarlarını korur."
                ),
            ),
        },
    };
    unsafe {
        draw_text(
            dc,
            &sub,
            rect(s, 28.0, 62.0, width_dip - 56.0, 40.0),
            f.sub,
            MUTED,
            DT_LEFT | DT_TOP | DT_WORDBREAK,
        );
    }

    // Install location as plain static text: no field, no border, nothing
    // that looks editable.
    unsafe {
        let location_label = match kind {
            InstallKind::Fresh => t("Installs to", "Kurulacak yer"),
            _ => t("Installed at", "Kurulu yer"),
        };
        draw_text(
            dc,
            &location_label,
            rect(s, 28.0, 106.0, width_dip - 56.0, 16.0),
            f.small,
            FAINT,
            DT_LEFT | DT_TOP | DT_SINGLELINE,
        );
        let path = target_dir(st).to_string_lossy().to_string();
        draw_text(
            dc,
            &path,
            rect(s, 28.0, 124.0, width_dip - 56.0, 22.0),
            f.body,
            TEXT,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS | DT_PATH_ELLIPSIS,
        );
    }

    draw_check_row(
        st,
        dc,
        buf,
        w,
        h,
        &f.body,
        ID_CHECK1,
        28.0,
        190.0,
        st.cb_windows,
        &t("Start with Windows", "Windows ile başlat"),
    );
    let launch_label = match kind {
        InstallKind::Fresh => t("Launch clipo after installing", "Kurduktan sonra clipo'yu aç"),
        InstallKind::Update => t("Launch clipo after updating", "Güncelledikten sonra clipo'yu aç"),
        InstallKind::Repair => t("Launch clipo after repairing", "Onardıktan sonra clipo'yu aç"),
    };
    draw_check_row(
        st,
        dc,
        buf,
        w,
        h,
        &f.body,
        ID_CHECK2,
        28.0,
        228.0,
        st.cb_launch,
        &launch_label,
    );

    draw_error(st, dc, f, 258.0);
    let by = 284.0;
    let primary_label = match kind {
        InstallKind::Fresh => t("Install", "Kur"),
        InstallKind::Update => t("Update", "Güncelle"),
        InstallKind::Repair => t("Repair", "Onar"),
    };
    draw_buttons(
        st,
        dc,
        buf,
        w,
        h,
        f,
        by,
        Some((ID_PRIMARY, primary_label, true)),
        t("Cancel", "İptal"),
    );
}

fn draw_uninstall_ready(st: &mut State, dc: HDC, buf: &mut [u8], w: i32, h: i32, f: &Fonts) {
    let s = st.scale;
    let width_dip = 460.0;
    let sub = t(
        "Removes clipo and its shortcuts.",
        "clipo'yu ve kısayollarını kaldırır.",
    );
    unsafe {
        draw_text(
            dc,
            &sub,
            rect(s, 28.0, 62.0, width_dip - 56.0, 48.0),
            f.sub,
            MUTED,
            DT_LEFT | DT_TOP | DT_WORDBREAK,
        );
    }
    draw_check_row(
        st,
        dc,
        buf,
        w,
        h,
        &f.body,
        ID_CHECK1,
        28.0,
        132.0,
        st.cb_settings,
        &t("Delete my settings and history", "Ayarlarımı ve geçmişimi sil"),
    );
    draw_check_row(
        st,
        dc,
        buf,
        w,
        h,
        &f.body,
        ID_CHECK2,
        28.0,
        172.0,
        st.cb_shots,
        &t(
            "Delete my screenshots and recordings",
            "Ekran görüntülerimi ve videolarımı sil",
        ),
    );
    unsafe {
        draw_text(
            dc,
            &t(
                "Only files clipo saved in your screenshots and videos folders.",
                "Yalnızca clipo'nun ekran görüntülerini ve videolarını kaydettiği dosyalar.",
            ),
            rect(s, 58.0, 198.0, width_dip - 90.0, 18.0),
            f.small,
            FAINT,
            DT_LEFT | DT_TOP | DT_SINGLELINE,
        );
    }

    draw_error(st, dc, f, 224.0);
    let by = 264.0;
    draw_buttons(
        st,
        dc,
        buf,
        w,
        h,
        f,
        by,
        Some((
            ID_PRIMARY,
            t("Uninstall", "Kaldır"),
            true,
        )),
        t("Cancel", "İptal"),
    );
}

fn draw_error(st: &State, dc: HDC, f: &Fonts, y: f32) {
    if let Some(err) = &st.error {
        unsafe {
            draw_text(
                dc,
                err,
                rect(st.scale, 28.0, y, 404.0, 34.0),
                f.small,
                DANGER,
                DT_LEFT | DT_TOP | DT_WORDBREAK,
            );
        }
    }
}

fn draw_done(st: &mut State, dc: HDC, buf: &mut [u8], w: i32, h: i32, f: &Fonts) {
    let s = st.scale;
    let width_dip = 460.0;
    // Big tick in a white disc, popping in with a small overshoot and the
    // tick drawing itself.
    let dt = st.done_t.clamp(0.0, 1.0);
    let pop = 0.55 + 0.45 * ease_out_back(dt);
    let base_disc = rect(s, 28.0, 92.0, 44.0, 44.0);
    let disc = scale_rect(base_disc, pop);
    fill_round(buf, w, h, disc, ((disc.right - disc.left) as f32) / 2.0, ACCENT);
    let c = (base_disc.left + base_disc.right) as f32 / 2.0;
    let cy = (base_disc.top + base_disc.bottom) as f32 / 2.0;
    let tick = ((dt - 0.22) / 0.45).clamp(0.0, 1.0);
    if tick > 0.0 {
        let x1 = c - px(s, 9.0) as f32;
        let y1 = cy;
        let x2 = c - px(s, 2.5) as f32;
        let y2 = cy + px(s, 6.5) as f32;
        let x3 = c + px(s, 10.0) as f32;
        let y3 = cy - px(s, 6.0) as f32;
        let l1 = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
        let l2 = ((x3 - x2).powi(2) + (y3 - y2).powi(2)).sqrt();
        let drawn = (l1 + l2) * tick;
        let thick = px(s, 2.6) as f32 * (0.8 + 0.2 * pop.min(1.05));
        if drawn <= l1 {
            let f = if l1 > 0.0 { drawn / l1 } else { 0.0 };
            line_aa(buf, w, h, x1, y1, x1 + (x2 - x1) * f, y1 + (y2 - y1) * f, thick, ON_ACCENT);
        } else {
            line_aa(buf, w, h, x1, y1, x2, y2, thick, ON_ACCENT);
            let f = if l2 > 0.0 { ((drawn - l1) / l2).clamp(0.0, 1.0) } else { 0.0 };
            line_aa(buf, w, h, x2, y2, x2 + (x3 - x2) * f, y2 + (y3 - y2) * f, thick, ON_ACCENT);
        }
    }
    let msg = match st.mode {
        Mode::Install => {
            if st.cb_launch {
                t("clipo is starting now.", "clipo şimdi açılıyor.")
            } else {
                t(
                    "You can open clipo from the Start Menu.",
                    "clipo'yu Başlat menüsünden açabilirsin.",
                )
            }
        }
        Mode::Uninstall => t(
            "You can close this window.",
            "Bu pencereyi kapatabilirsin.",
        ),
    };
    unsafe {
        let fade = ease_out(((st.done_t - 0.25) / 0.6).clamp(0.0, 1.0));
        let rise = (1.0 - ease_out(((st.done_t - 0.2) / 0.65).clamp(0.0, 1.0))) * 6.0;
        draw_text(
            dc,
            &msg,
            rect(s, 86.0, 98.0 + rise, width_dip - 120.0, 50.0),
            f.body,
            mix(0x000000, MUTED, fade),
            DT_LEFT | DT_TOP | DT_WORDBREAK,
        );
    }
    let by = match st.mode {
        Mode::Install => 284.0,
        Mode::Uninstall => 264.0,
    };
    draw_single_button(
        st,
        dc,
        buf,
        w,
        h,
        f,
        by,
        ID_DONE,
        &t("Close", "Kapat"),
    );
}

fn draw_check_row(
    st: &mut State,
    dc: HDC,
    buf: &mut [u8],
    w: i32,
    h: i32,
    font: &HFONT,
    id: u32,
    x: f32,
    y: f32,
    _checked: bool,
    label: &str,
) {
    let s = st.scale;
    let width_dip = 460.0;
    let idx = if id == ID_CHECK1 { 0 } else { 1 };
    let cv = st.check_t[idx].clamp(0.0, 1.0);
    let hv = st.hover_t[id as usize];
    let box_rect = rect(s, x, y, 20.0, 20.0);
    let edge = mix(mix(BORDER, MUTED, hv), ACCENT, cv);
    fill_round(buf, w, h, box_rect, px(s, 6.0) as f32, edge);
    let inner = RECT {
        left: box_rect.left + px(s, 1.4),
        top: box_rect.top + px(s, 1.4),
        right: box_rect.right - px(s, 1.4),
        bottom: box_rect.bottom - px(s, 1.4),
    };
    fill_round(buf, w, h, inner, px(s, 4.6) as f32, mix(SURFACE, ACCENT, cv));
    if cv > 0.02 {
        // The tick draws itself in as the box fills.
        let progress = ((cv - 0.12) / 0.88).clamp(0.0, 1.0);
        let shrink = 0.78 + 0.22 * cv;
        let l = box_rect.left as f32;
        let tt = box_rect.top as f32;
        let cx = l + 10.0 * s;
        let cy = tt + 10.0 * s;
        let pt = |x: f32, y: f32| (cx + x * s * shrink, cy + y * s * shrink);
        let (x1, y1) = pt(-5.3, 0.2);
        let (x2, y2) = pt(-1.7, 3.8);
        let (x3, y3) = pt(4.7, -3.3);
        let l1 = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
        let l2 = ((x3 - x2).powi(2) + (y3 - y2).powi(2)).sqrt();
        let total = l1 + l2;
        let drawn = total * progress;
        let thick = 2.1 * s * shrink;
        if drawn <= l1 {
            let f = if l1 > 0.0 { drawn / l1 } else { 0.0 };
            line_aa(buf, w, h, x1, y1, x1 + (x2 - x1) * f, y1 + (y2 - y1) * f, thick, ON_ACCENT);
        } else {
            line_aa(buf, w, h, x1, y1, x2, y2, thick, ON_ACCENT);
            let f = if l2 > 0.0 { ((drawn - l1) / l2).clamp(0.0, 1.0) } else { 0.0 };
            line_aa(buf, w, h, x2, y2, x2 + (x3 - x2) * f, y2 + (y3 - y2) * f, thick, ON_ACCENT);
        }
    }
    unsafe {
        draw_text(
            dc,
            label,
            rect(s, x + 30.0, y, width_dip - x - 58.0, 20.0),
            *font,
            TEXT,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
        );
    }
    let row = rect(s, x - 6.0, y - 4.0, width_dip - x - 12.0, 28.0);
    st.hits.push((id, row));
}

fn draw_buttons(
    st: &mut State,
    dc: HDC,
    buf: &mut [u8],
    w: i32,
    h: i32,
    f: &Fonts,
    y: f32,
    primary: Option<(u32, String, bool)>,
    cancel_label: String,
) {
    let s = st.scale;
    let width_dip = 460.0;
    let bh = 42.0;
    let cancel_w = 108.0;
    let cancel_rect = rect(s, width_dip - 28.0 - cancel_w, y, cancel_w, bh);
    draw_pill_button(st, dc, buf, w, h, &f.btn, cancel_rect, &cancel_label, false, ID_CANCEL);
    if let Some((id, label, primary_style)) = primary {
        let pw = 132.0;
        let p_rect = rect(s, width_dip - 28.0 - cancel_w - 10.0 - pw, y, pw, bh);
        draw_pill_button(st, dc, buf, w, h, &f.btn, p_rect, &label, primary_style, id);
    }
}

fn draw_single_button(
    st: &mut State,
    dc: HDC,
    buf: &mut [u8],
    w: i32,
    h: i32,
    f: &Fonts,
    y: f32,
    id: u32,
    label: &str,
) {
    let s = st.scale;
    let width_dip = 460.0;
    let r = rect(s, width_dip - 28.0 - 132.0, y, 132.0, 42.0);
    draw_pill_button(st, dc, buf, w, h, &f.btn, r, label, true, id);
}

fn draw_pill_button(
    st: &mut State,
    dc: HDC,
    buf: &mut [u8],
    w: i32,
    h: i32,
    font: &HFONT,
    r: RECT,
    label: &str,
    primary: bool,
    id: u32,
) {
    let hv = st.hover_t[id as usize].clamp(0.0, 1.0);
    let pv = st.press_t[id as usize].clamp(0.0, 1.0);
    let shrink = 1.0 - 0.035 * pv;
    let rr = scale_rect(r, shrink);
    let radius = (rr.bottom - rr.top) as f32 / 2.0;
    if primary {
        let base = mix(mix(ACCENT, ACCENT_HOVER, hv), 0xD4D4D4, pv);
        fill_round(buf, w, h, rr, radius, base);
        unsafe {
            draw_text(
                dc,
                label,
                rr,
                *font,
                ON_ACCENT,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
    } else {
        let base = mix(mix(SURFACE, HOVER, hv), 0x1F1F1F, pv);
        draw_card(buf, w, h, rr, radius, base);
        unsafe {
            draw_text(
                dc,
                label,
                rr,
                *font,
                TEXT,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
    }
    st.hits.push((id, r));
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

fn point_from_lparam(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xFFFF) as i16 as i32,
        ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn hit_at(st: &State, x: i32, y: i32) -> Option<u32> {
    st.hits
        .iter()
        .rev()
        .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
        .map(|(id, _)| *id)
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn run_primary(hwnd: HWND) {
    let result = STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let st = guard.as_mut()?;
        if st.phase != Phase::Ready {
            return Some(Ok(()));
        }
        let res = match st.mode {
            Mode::Install => do_install(st),
            Mode::Uninstall => do_uninstall(st),
        };
        match res {
            Ok(()) => {
                st.error = None;
                st.snapshot = if st.last_frame.is_empty() {
                    None
                } else {
                    Some(st.last_frame.clone())
                };
                st.phase = Phase::Done;
                st.page_t = 0.0;
                st.done_t = 0.0;
                if st.mode == Mode::Uninstall {
                    st.cleanup_dir = Some(current_install_dir());
                }
                Some(Ok(()))
            }
            Err(e) => {
                st.error = Some(e);
                Some(Err(()))
            }
        }
    });
    let _ = result;
    arm_timer(hwnd);
    invalidate(hwnd);
}

fn click(hwnd: HWND, id: u32) {
    match id {
        ID_CLOSE | ID_CANCEL | ID_DONE => begin_close(hwnd),
        ID_PRIMARY => run_primary(hwnd),
        ID_CHECK1 => {
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.mode == Mode::Install {
                        st.cb_windows = !st.cb_windows;
                    } else {
                        st.cb_settings = !st.cb_settings;
                    }
                }
            });
            arm_timer(hwnd);
            invalidate(hwnd);
        }
        ID_CHECK2 => {
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.mode == Mode::Install {
                        st.cb_launch = !st.cb_launch;
                    } else {
                        st.cb_shots = !st.cb_shots;
                    }
                }
            });
            arm_timer(hwnd);
            invalidate(hwnd);
        }
        _ => {}
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint_window(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if wparam.0 == TIMER_ANIM {
                    tick(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = point_from_lparam(lparam);
                let dragging = STATE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(st) = guard.as_mut() else { return false };
                    if st.dragging {
                        let (sx, sy) = cursor_point();
                        let nx = st.drag_win.0 + sx - st.drag_mouse.0;
                        let ny = st.drag_win.1 + sy - st.drag_mouse.1;
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        st.base_pos = (nx, ny);
                        st.last_y = ny;
                        return true;
                    }
                    let hit = hit_at(st, x, y);
                    let changed = st.hover != hit;
                    st.hover = hit;
                    changed
                });
                if dragging {
                    arm_timer(hwnd);
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hit_test = (lparam.0 & 0xFFFF) as u16;
                if hit_test == HTCLIENT as u16 {
                    let over = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .is_some_and(|s| s.hover.is_some())
                    });
                    let cur = if over { IDC_HAND } else { IDC_ARROW };
                    if let Ok(c) = LoadCursorW(None, cur) {
                        let _ = SetCursor(Some(c));
                    }
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point_from_lparam(lparam);
                let hit = STATE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(st) = guard.as_mut() else {
                        return None;
                    };
                    if st.closing {
                        return None;
                    }
                    let hit = hit_at(st, x, y);
                    trace(&format!("down {x},{y} hit={hit:?}"));
                    if let Some(id) = hit {
                        st.pressed = Some(id);
                    } else {
                        // Drag the borderless window from any empty spot.
                        let (mx, my) = cursor_point();
                        let mut wr = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut wr);
                        st.dragging = true;
                        st.drag_mouse = (mx, my);
                        st.drag_win = (wr.left, wr.top);
                        let _ = SetCapture(hwnd);
                    }
                    hit
                });
                if hit.is_some() {
                    arm_timer(hwnd);
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = point_from_lparam(lparam);
                let id = STATE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let Some(st) = guard.as_mut() else { return None };
                    if st.dragging {
                        st.dragging = false;
                        let _ = ReleaseCapture();
                        return None;
                    }
                    let pressed = st.pressed.take();
                    if pressed == hit_at(st, x, y) {
                        pressed
                    } else {
                        None
                    }
                });
                trace(&format!("up {x},{y} id={id:?}"));
                arm_timer(hwnd);
                if let Some(id) = id {
                    click(hwnd, id);
                } else {
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == 0x1B {
                    begin_close(hwnd);
                } else if wparam.0 == 0x0D {
                    let phase_done = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .is_some_and(|s| s.phase == Phase::Done)
                    });
                    if phase_done {
                        begin_close(hwnd);
                    } else {
                        run_primary(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = ReleaseCapture();
                let cleanup = STATE.with(|cell| {
                    cell.borrow_mut()
                        .as_mut()
                        .and_then(|st| st.cleanup_dir.take())
                });
                if let Some(dir) = cleanup {
                    schedule_dir_cleanup(&dir);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn cursor_point() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_name_matching() {
        assert!(stem_matches(
            "clipo_{date}_{time}",
            "clipo_2026-12-15_18-06-42"
        ));
        assert!(stem_matches("Screenshot {date} {time}", "Screenshot 2026-12-15 18-06-42"));
        assert!(!stem_matches("clipo_{date}_{time}", "holiday"));
        assert!(!stem_matches("{date}_{time}", "26-12-15_18-06-42"));
    }

    #[test]
    fn delete_clipo_files_only_removes_matching_extension() {
        let dir = std::env::temp_dir().join(format!("clipo-delete-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let keep = ["holiday.mp4", "clipo_2026-12-15_18-06-42.png"];
        let gone = ["clipo_2026-12-15_18-06-42.mp4"];
        for name in keep.iter().chain(gone.iter()) {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        delete_clipo_files(&dir, "clipo_{date}_{time}", &["mp4"], None);
        assert!(!dir.join(gone[0]).exists());
        for name in keep {
            assert!(dir.join(name).exists(), "{name} should stay");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_installation_kind() {
        assert_eq!(install_kind_for(None), InstallKind::Fresh);
        let old = ExistingInstall {
            dir: PathBuf::from(r"C:\clipo"),
            version: Some("0.5.4".to_string()),
        };
        assert_eq!(install_kind_for(Some(&old)), InstallKind::Update);
        let same = ExistingInstall {
            dir: PathBuf::from(r"C:\clipo"),
            version: Some(VERSION.to_string()),
        };
        assert_eq!(install_kind_for(Some(&same)), InstallKind::Repair);
        let unknown = ExistingInstall {
            dir: PathBuf::from(r"C:\clipo"),
            version: None,
        };
        assert_eq!(install_kind_for(Some(&unknown)), InstallKind::Update);
    }

    #[test]
    fn json_string_values() {
        let text = r#"{"save_dir": "C:\\Users\\Alper\\Pictures\\clipo", "filename_pattern": "clipo_{date}_{time}"}"#;
        assert_eq!(
            json_string(text, "save_dir").as_deref(),
            Some(r"C:\Users\Alper\Pictures\clipo")
        );
        assert_eq!(
            json_string(text, "filename_pattern").as_deref(),
            Some("clipo_{date}_{time}")
        );
        assert_eq!(json_string(text, "missing"), None);
    }
}

// Keep these imports referenced on every feature set.
