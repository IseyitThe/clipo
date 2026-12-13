//! System tray icon, its menu, and the messages it sends back.

use std::mem::size_of;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, CreateBitmap, DeleteObject};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
    NOTIFYICONDATAW, NOTIFYICON_VERSION_4, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};

use crate::app::Command;
use crate::i18n::t;

const TRAY_ID: u32 = 1;
pub const WM_TRAY: u32 = WM_APP + 2;

const ID_CAPTURE: usize = 1;
const ID_FULLSCREEN: usize = 2;
const ID_OPEN: usize = 3;
const ID_SETTINGS: usize = 4;
const ID_QUIT: usize = 5;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    data: NOTIFYICONDATAW,
}

impl Tray {
    pub fn new(hwnd: HWND, tooltip: &str) -> Result<Self> {
        let icon = create_icon()?;
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        set_tooltip(&mut data, tooltip);

        unsafe {
            Shell_NotifyIconW(NIM_ADD, &data).ok()?;
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4 as u32;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }

        Ok(Self { hwnd, icon, data })
    }

    pub fn set_tooltip(&mut self, text: &str) {
        set_tooltip(&mut self.data, text);
        unsafe {
            let _ = Shell_NotifyIconW(
                windows::Win32::UI::Shell::NIM_MODIFY,
                &self.data,
            );
        }
    }

    /// Consume tray messages. Returns true when the message belonged to us.
    pub fn handle(&self, msg: u32, lparam: LPARAM) -> bool {
        if msg != WM_TRAY {
            return false;
        }
        // NOTIFYICON_VERSION_4 packs the event in the low word of lParam.
        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => Command::TogglePanel.post(self.hwnd),
            WM_RBUTTONUP | WM_CONTEXTMENU => self.show_menu(),
            _ => {}
        }
        true
    }

    fn show_menu(&self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, ID_CAPTURE, &HSTRING::from(t("tray.capture")));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_FULLSCREEN,
                &HSTRING::from(t("tray.fullscreen")),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_OPEN, &HSTRING::from(t("tray.open")));
            let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &HSTRING::from(t("tray.settings")));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, &HSTRING::from(t("tray.quit")));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);

            let _ = SetForegroundWindow(self.hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            match command.0 as usize {
                ID_CAPTURE => Command::CaptureArea.post(self.hwnd),
                ID_FULLSCREEN => Command::CaptureFullscreen.post(self.hwnd),
                ID_OPEN => Command::TogglePanel.post(self.hwnd),
                ID_SETTINGS => Command::OpenSettings.post(self.hwnd),
                ID_QUIT => Command::Quit.post(self.hwnd),
                _ => {}
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.icon);
        }
    }
}

fn set_tooltip(data: &mut NOTIFYICONDATAW, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().take(127).collect();
    data.szTip = [0; 128];
    data.szTip[..wide.len()].copy_from_slice(&wide);
}

/// Four corner brackets with a dot: a crop mark, drawn straight into a 32x32
/// BGRA bitmap so the binary needs no icon file.
fn create_icon() -> Result<HICON> {
    const S: usize = 32;
    let mut pixels = vec![0u8; S * S * 4];

    let set = |px: &mut [u8], x: usize, y: usize| {
        let i = (y * S + x) * 4;
        px[i] = 0xFF;
        px[i + 1] = 0xFF;
        px[i + 2] = 0xFF;
        px[i + 3] = 0xFF;
    };

    let margin = 3usize;
    let arm = 11usize;
    let thick = 3usize;
    let far = S - margin;

    for y in margin..far {
        for x in margin..far {
            let near_left = x < margin + arm;
            let near_right = x >= far - arm;
            let near_top = y < margin + arm;
            let near_bottom = y >= far - arm;
            let on_left = x < margin + thick;
            let on_right = x >= far - thick;
            let on_top = y < margin + thick;
            let on_bottom = y >= far - thick;

            let horizontal = (near_left || near_right) && (on_top || on_bottom);
            let vertical = (on_left || on_right) && (near_top || near_bottom);
            if horizontal || vertical {
                set(&mut pixels, x, y);
            }
        }
    }

    // Centre dot.
    for y in 14..18 {
        for x in 14..18 {
            set(&mut pixels, x, y);
        }
    }

    unsafe {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: S as i32,
            biHeight: -(S as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let color = CreateBitmap(
            S as i32,
            S as i32,
            1,
            32,
            Some(pixels.as_ptr() as *const core::ffi::c_void),
        );
        let mask = CreateBitmap(
            S as i32,
            S as i32,
            1,
            1,
            Some(vec![0u8; S * S / 8].as_ptr() as *const core::ffi::c_void),
        );
        let _ = header;

        let info = ICONINFO {
            fIcon: TRUE,
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        };
        let icon = CreateIconIndirect(&info)?;
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        Ok(icon)
    }
}
