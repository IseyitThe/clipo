//! System tray icon, its menu, and the messages it sends back.

use std::mem::size_of;

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
    NOTIFYICONDATAW, NOTIFYICON_VERSION_4, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};

use crate::app::Command;
use crate::i18n::t;

const TRAY_ID: u32 = 1;
pub const WM_TRAY: u32 = WM_APP + 2;

/// Left click arrives as NIN_SELECT when the icon uses version 4.
pub const NIN_SELECT: u32 = 0x0400;
pub const NIN_KEYSELECT: u32 = 0x0401;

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
        // Version 4 packs the event in the low word of lParam, and reports a
        // left click as NIN_SELECT rather than WM_LBUTTONUP.
        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            NIN_SELECT | NIN_KEYSELECT => Command::TogglePanel.post(self.hwnd),
            WM_CONTEXTMENU => self.show_menu(),
            _ => {}
        }
        true
    }

    pub fn show_menu(&self) {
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

/// Where the shell put our icon, in screen coordinates. Used by the dev tests.
pub fn icon_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut id = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    id.guidItem = windows::core::GUID::zeroed();
    let rect = unsafe { Shell_NotifyIconGetRect(&id) }.ok()?;
    Some((rect.left, rect.top, rect.right, rect.bottom))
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

/// Renders the tray icon into a PNG so the actual glyph can be inspected.
pub fn dump_icon(path: &std::path::Path) -> bool {
    use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, SelectObject};

    let Ok(icon) = create_icon() else {
        return false;
    };
    const S: u32 = 32;
    let mut pixels = vec![0u8; (S * S * 4) as usize];
    for px in pixels.chunks_exact_mut(4) {
        px[0] = 0x20;
        px[1] = 0x20;
        px[2] = 0x20;
        px[3] = 0xFF;
    }

    let info = windows::Win32::Graphics::Gdi::BITMAPINFO {
        bmiHeader: windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
            biSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32,
            biWidth: S as i32,
            biHeight: -(S as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = windows::Win32::Graphics::Gdi::CreateDIBSection(
            Some(dc),
            &info,
            windows::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(dc);
            return false;
        };
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        let old = SelectObject(dc, bitmap.into());
        let drawn = windows::Win32::UI::WindowsAndMessaging::DrawIconEx(
            dc,
            0,
            0,
            icon,
            S as i32,
            S as i32,
            0,
            None,
            windows::Win32::UI::WindowsAndMessaging::DI_NORMAL,
        )
        .is_ok();
        let _ = SelectObject(dc, old);
        std::ptr::copy_nonoverlapping(bits as *const u8, pixels.as_mut_ptr(), pixels.len());
        let _ = windows::Win32::Graphics::Gdi::DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(icon);

        if !drawn {
            return false;
        }

        let frame = crate::capture::Frame {
            width: S,
            height: S,
            bgra: pixels,
        };
        crate::encode::save_png(&frame, path).is_ok()
    }
}

/// Four corner brackets with a dot: a crop mark.
///
/// Built as a 32-bit ICONIMAGE and handed to CreateIconFromResourceEx, which
/// honours the alpha channel. (A 32bpp HBITMAP from CreateBitmap does not, and
/// the result is an invisible icon.)
fn create_icon() -> Result<HICON> {
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, LR_DEFAULTCOLOR};

    const S: usize = 32;
    let mut pixels = vec![[0u8; 4]; S * S];

    let mut set = |x: usize, y: usize| {
        if x < S && y < S {
            pixels[y * S + x] = [0xFF, 0xFF, 0xFF, 0xFF];
        }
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
                set(x, y);
            }
        }
    }

    for y in 14..18 {
        for x in 14..18 {
            set(x, y);
        }
    }

    // ICONIMAGE: BITMAPINFOHEADER, then the XOR bitmap bottom-up, then the
    // 1bpp AND mask (all zero: fully opaque, alpha decides).
    let mut data = Vec::with_capacity(40 + S * S * 4 + S * 4);
    let push_u32 = |data: &mut Vec<u8>, v: u32| data.extend_from_slice(&v.to_le_bytes());
    let push_i32 = |data: &mut Vec<u8>, v: i32| data.extend_from_slice(&v.to_le_bytes());

    push_u32(&mut data, 40);
    push_i32(&mut data, S as i32);
    push_i32(&mut data, (S * 2) as i32);
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&32u16.to_le_bytes());
    push_u32(&mut data, 0);
    push_u32(&mut data, (S * S * 4) as u32);
    push_i32(&mut data, 0);
    push_i32(&mut data, 0);
    push_u32(&mut data, 0);
    push_u32(&mut data, 0);

    for y in (0..S).rev() {
        for x in 0..S {
            data.extend_from_slice(&pixels[y * S + x]);
        }
    }
    data.extend(std::iter::repeat_n(0u8, S * 4));

    unsafe {
        CreateIconFromResourceEx(&data, true, 0x0003_0000, S as i32, S as i32, LR_DEFAULTCOLOR)
    }
}