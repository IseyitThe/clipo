//! Small GDI surface: a DIB section we can blit and draw text into.

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;

use crate::capture::Frame;

pub struct Surface {
    pub hdc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pub width: i32,
    pub height: i32,
    pub bgra: *mut u8,
}

impl Surface {
    /// Wrap a captured frame. `darken` multiplies RGB by `factor`.
    pub fn from_frame(frame: &Frame, darken: Option<f32>) -> Option<Self> {
        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return None;
            }

            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: frame.width as i32,
                    biHeight: -(frame.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(
                Some(hdc),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            ) {
                Ok(b) => b,
                Err(_) => {
                    let _ = DeleteDC(hdc);
                    return None;
                }
            };

            let old = SelectObject(hdc, bitmap.into());
            let bgra = bits as *mut u8;
            if bgra.is_null() {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(hdc);
                return None;
            }

            std::ptr::copy_nonoverlapping(frame.bgra.as_ptr(), bgra, frame.bgra.len());

            if let Some(factor) = darken {
                let count = (frame.width * frame.height) as usize;
                for i in 0..count {
                    let p = bgra.add(i * 4);
                    *p = (*p as f32 * factor) as u8;
                    *p.add(1) = (*p.add(1) as f32 * factor) as u8;
                    *p.add(2) = (*p.add(2) as f32 * factor) as u8;
                }
            }

            Some(Self {
                hdc,
                bitmap,
                old,
                width: frame.width as i32,
                height: frame.height as i32,
                bgra,
            })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.hdc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.hdc);
        }
    }
}

pub fn blit(dst: HDC, src: &Surface, src_rect: RECT, dst_x: i32, dst_y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let _ = BitBlt(
            dst,
            dst_x,
            dst_y,
            w,
            h,
            Some(src.hdc),
            src_rect.left,
            src_rect.top,
            SRCCOPY,
        );
    }
}

pub fn fill(dc: HDC, rect: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        if brush.is_invalid() {
            return;
        }
        let _ = FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
    }
}

pub fn frame_rect(dc: HDC, rect: RECT, color: u32, thickness: i32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        if brush.is_invalid() {
            return;
        }
        for i in 0..thickness.max(1) {
            let mut r = rect;
            r.left += i;
            r.top += i;
            r.right -= i;
            r.bottom -= i;
            let _ = FrameRect(dc, &r, brush);
        }
        let _ = DeleteObject(brush.into());
    }
}

pub fn round_rect(dc: HDC, rect: RECT, color: u32, radius: i32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(color));
        if brush.is_invalid() || pen.is_invalid() {
            return;
        }
        let old_brush = SelectObject(dc, brush.into());
        let old_pen = SelectObject(dc, pen.into());
        let _ = RoundRect(dc, rect.left, rect.top, rect.right, rect.bottom, radius, radius);
        let _ = SelectObject(dc, old_pen);
        let _ = SelectObject(dc, old_brush);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

pub struct Text {
    font: HFONT,
}

impl Text {
    pub fn new(size_px: i32, bold: bool) -> Option<Self> {
        unsafe {
            let mut lf = LOGFONTW::default();
            lf.lfHeight = -size_px;
            lf.lfWeight = if bold { 600 } else { 400 };
            lf.lfCharSet = DEFAULT_CHARSET;
            lf.lfQuality = CLEARTYPE_QUALITY;
            lf.lfPitchAndFamily = (DEFAULT_PITCH.0 | VARIABLE_PITCH.0) as u8;
            let name: Vec<u16> = "Segoe UI Variable Text".encode_utf16().take(31).collect();
            lf.lfFaceName[..name.len()].copy_from_slice(&name);

            let font = CreateFontIndirectW(&lf);
            if font.is_invalid() {
                return None;
            }
            Some(Self { font })
        }
    }

    pub fn draw(&self, dc: HDC, text: &str, rect: RECT, color: u32, centered: bool) {
        unsafe {
            let old = SelectObject(dc, self.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(color));
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            let mut r = rect;
            let mut flags = DT_SINGLELINE | DT_VCENTER;
            if centered {
                flags |= DT_CENTER;
            }
            let _ = DrawTextW(dc, &mut wide, &mut r, flags);
            let _ = SelectObject(dc, old);
        }
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.into());
        }
    }
}
