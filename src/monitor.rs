//! Monitor enumeration: rectangles, work areas, DPI and names.

use windows::Win32::Foundation::{LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_win32(r: RECT) -> Self {
        Self {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn to_win32(&self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    pub hmon: HMONITOR,
    pub rect: RectI,
    pub work: RectI,
    pub primary: bool,
    pub name: String,
    pub dpi: u32,
}

impl Monitor {
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

struct EnumState {
    items: Vec<Monitor>,
}

unsafe extern "system" fn enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    unsafe {
        let state = &mut *(data.0 as *mut EnumState);

        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut name = String::new();

        // MONITORINFOEXW gives us the device name; MONITORINFO is a prefix of it,
        // so use the extended struct and read the common fields through `info`.
        let mut ex = windows::Win32::Graphics::Gdi::MONITORINFOEXW::default();
        ex.monitorInfo.cbSize = std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFOEXW>()
            as u32;
        if GetMonitorInfoW(hmon, &mut ex.monitorInfo as *mut _ as *mut MONITORINFO).as_bool() {
            info = ex.monitorInfo;
            let len = ex
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(ex.szDevice.len());
            name = String::from_utf16_lossy(&ex.szDevice[..len]);
        }

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);

        state.items.push(Monitor {
            hmon,
            rect: RectI::from_win32(info.rcMonitor),
            work: RectI::from_win32(info.rcWork),
            primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
            name,
            dpi: dpi_x,
        });
        TRUE
    }
}

pub fn enumerate() -> Vec<Monitor> {
    let mut state = EnumState { items: Vec::new() };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut state as *mut _ as isize),
        );
    }
    state.items
}

pub fn primary() -> Option<Monitor> {
    let all = enumerate();
    all.iter().find(|m| m.primary).cloned().or_else(|| all.first().cloned())
}

/// Monitor that contains the point, or the closest one.
pub fn at_point(x: i32, y: i32) -> Option<Monitor> {
    let all = enumerate();
    all.iter()
        .find(|m| m.rect.contains(x, y))
        .cloned()
        .or_else(|| primary())
}

pub fn virtual_bounds() -> RectI {
    let all = enumerate();
    if all.is_empty() {
        return RectI::new(0, 0, 1920, 1080);
    }
    let left = all.iter().map(|m| m.rect.x).min().unwrap_or(0);
    let top = all.iter().map(|m| m.rect.y).min().unwrap_or(0);
    let right = all.iter().map(|m| m.rect.right()).max().unwrap_or(1920);
    let bottom = all.iter().map(|m| m.rect.bottom()).max().unwrap_or(1080);
    RectI::new(left, top, right - left, bottom - top)
}
