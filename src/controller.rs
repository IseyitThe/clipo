//! The message loop and the hidden window that owns the tray icon and hotkeys.

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

use crate::app::{Command, WM_CLIPO};
use crate::hotkeys::Hotkeys;
use crate::tray::Tray;
use crate::{flow, i18n, panel, state, storage};

const CLASS: PCWSTR = w!("clipo.controller");

pub fn run() -> Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        // A real (but invisible) window: the shell needs one for the tray icon.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("clipo"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        let settings = storage::load_settings();
        i18n::init(&settings.language);
        let limit = settings.history_limit.max(1) as usize;
        let history = storage::load_history(limit);

        let bindings = bindings_for(&settings);

        state::init(hwnd, settings, history);

        let tray = Tray::new(hwnd, "clipo")?;
        let mut hotkeys = Hotkeys::register(hwnd, &bindings);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd == hwnd && tray.handle(msg.message, msg.lParam) {
                continue;
            }
            match msg.message {
                WM_HOTKEY => {
                    let id = msg.wParam.0 as i32;
                    if let Some(command) = hotkeys.resolve(id) {
                        dispatch(command);
                    }
                }
                WM_CLIPO => {
                    if let Some(command) = Command::from_wparam(msg.wParam.0) {
                        if command == Command::ReloadHotkeys {
                            hotkeys.unregister_all(hwnd);
                            let settings = state::with(|s| s.settings.clone());
                            hotkeys = Hotkeys::register(hwnd, &bindings_for(&settings));
                        } else {
                            dispatch(command);
                        }
                    }
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        hotkeys.unregister_all(hwnd);
        Ok(())
    }
}

fn bindings_for(settings: &storage::Settings) -> Vec<(String, Command)> {
    vec![
        (settings.hotkeys.capture_area.clone(), Command::CaptureArea),
        (
            settings.hotkeys.capture_fullscreen.clone(),
            Command::CaptureFullscreen,
        ),
        (settings.hotkeys.open_panel.clone(), Command::TogglePanel),
    ]
}

fn dispatch(command: Command) {
    match command {
        Command::CaptureArea => {
            panel::hide();
            flow::capture_area();
        }
        Command::CaptureFullscreen => {
            panel::hide();
            flow::capture_fullscreen();
        }
        Command::TogglePanel => panel::toggle(),
        Command::OpenSettings => panel::toggle(),
        Command::ReloadHotkeys => {}
        Command::Quit => {
            let hwnd = state::with(|s| s.controller);
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
