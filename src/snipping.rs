//! Swallow the Print Screen key while the "Disable Windows Snipping Tool"
//! option is on, so Windows does nothing at all when it is pressed.
//!
//! A low-level keyboard hook runs before the system delivers the key, so it
//! also stops an already-cached Snipping Tool shortcut without restarting
//! Explorer or touching the taskbar.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL,
};

static SWALLOW: AtomicBool = AtomicBool::new(false);
static HOOK: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && SWALLOW.load(Ordering::Relaxed) {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if info.vkCode == 0x2C {
            // VK_SNAPSHOT: consume both key down and key up. While the panel
            // is recording a binding, hand the press to the panel directly;
            // otherwise run a clipo binding for Print Screen if one exists.
            if wparam.0 as u32 == 0x0100 || wparam.0 as u32 == 0x0104 {
                if let Some(hwnd) = crate::panel::binding_listener() {
                    unsafe {
                        let _ =
                            windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                                Some(hwnd),
                                windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
                                WPARAM(0x2C),
                                LPARAM(0),
                            );
                    }
                } else if let Some(command) = print_screen_command() {
                    if let Some(controller) = state_controller() {
                        command.post(controller);
                    }
                } else {
                    crate::controller::trace("snipping: swallowed PrintScreen");
                }
            }
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn state_controller() -> Option<windows::Win32::Foundation::HWND> {
    crate::state::try_with(|s| s.controller)
}

fn print_screen_command() -> Option<crate::app::Command> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mods = unsafe {
        let mut mods = 0u32;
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
        mods
    };
    crate::state::try_with(|s| {
        let bindings = [
            (&s.settings.hotkeys.capture_area, crate::app::Command::CaptureArea),
            (
                &s.settings.hotkeys.capture_fullscreen,
                crate::app::Command::CaptureFullscreen,
            ),
            (&s.settings.hotkeys.open_panel, crate::app::Command::TogglePanel),
            (&s.settings.hotkeys.record_area, crate::app::Command::RecordArea),
        ];
        bindings.into_iter().find_map(|(spec, command)| {
            let (bound_mods, vk) = crate::hotkeys::parse(spec)?;
            (vk == 0x2C && bound_mods == mods).then_some(command)
        })
    })?
}

/// Turn Print Screen swallowing on or off. Installs or removes the hook on
/// the calling UI thread; its message loop drives the hook.
pub fn set_enabled(enabled: bool) -> bool {
    SWALLOW.store(enabled, Ordering::SeqCst);
    let current = HOOK.load(Ordering::SeqCst);
    if enabled && current == 0 {
        let module = match unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) } {
            Ok(module) => Some(module.into()),
            Err(_) => None,
        };
        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), module, 0) } {
            Ok(hook) => {
                HOOK.store(hook.0 as isize, Ordering::SeqCst);
                true
            }
            Err(error) => {
                crate::controller::trace(&format!("snipping hook failed: {error:?}"));
                false
            }
        }
    } else if !enabled && current != 0 {
        let hook = HHOOK(current as *mut core::ffi::c_void);
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
        HOOK.store(0, Ordering::SeqCst);
        true
    } else {
        true
    }
}

/// Drop the hook when the app exits.
pub fn shutdown() {
    let _ = set_enabled(false);
}
