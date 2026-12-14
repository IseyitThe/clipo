//! Small GDI surface: a DIB section we can blit and draw text into.

use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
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

impl Surface {
    /// A blank surface, used as a back buffer so a frame is never shown
    /// half-painted.
    pub fn blank(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(hdc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(hdc);
                return None;
            };
            let old = SelectObject(hdc, bitmap.into());
            Some(Self {
                hdc,
                bitmap,
                old,
                width,
                height,
                bgra: bits as *mut u8,
            })
        }
    }
}

impl Surface {
    /// A filled anti-aliased dot, used to build smooth thick lines.
    pub fn dot(&self, cx: f32, cy: f32, radius: f32, color: u32) {
        let rect = RECT {
            left: (cx - radius).floor() as i32,
            top: (cy - radius).floor() as i32,
            right: (cx + radius).ceil() as i32,
            bottom: (cy + radius).ceil() as i32,
        };
        self.fill_round_aa(rect, color, radius);
    }

    /// A thick line with soft edges: dots walked along every segment. GDI's own
    /// pens cannot anti-alias, and annotations are small and close up, so the
    /// difference is easy to see.
    pub fn stroke(&self, points: &[(f32, f32)], width: f32, color: u32) {
        let radius = (width * 0.5).max(0.6);
        for pair in points.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            let (dx, dy) = (x1 - x0, y1 - y0);
            let length = (dx * dx + dy * dy).sqrt();
            let steps = (length / radius.max(0.6)).ceil().max(1.0) as i32;
            for step in 0..=steps {
                let t = step as f32 / steps as f32;
                self.dot(x0 + dx * t, y0 + dy * t, radius, color);
            }
        }
        if points.len() == 1 {
            self.dot(points[0].0, points[0].1, radius, color);
        }
    }
}

/// Coverage of a pixel centre inside a rounded rectangle, 0..1.
fn coverage(x: f32, y: f32, rect: RECT, radius: f32) -> f32 {
    let left = rect.left as f32;
    let top = rect.top as f32;
    let right = rect.right as f32;
    let bottom = rect.bottom as f32;
    let r = radius.min((right - left) * 0.5).min((bottom - top) * 0.5);
    let cx = x.clamp(left + r, right - r);
    let cy = y.clamp(top + r, bottom - r);
    let dx = x - cx;
    let dy = y - cy;
    let d = (dx * dx + dy * dy).sqrt() - r;
    (0.5 - d).clamp(0.0, 1.0)
}

fn blend(dst: u8, src: f32, amount: f32) -> u8 {
    (dst as f32 * (1.0 - amount) + src * amount).clamp(0.0, 255.0) as u8
}

impl Surface {
    /// Antialiased rounded rectangle, written straight into the surface.
    /// The GDI RoundRect primitive has hard, stair-stepped corners.
    pub fn fill_round_aa(&self, rect: RECT, color: u32, radius: f32) {
        if self.bgra.is_null() {
            return;
        }
        // COLORREF is 0x00BBGGRR: the low byte is red.
        let r = (color & 0xFF) as f32;
        let g = ((color >> 8) & 0xFF) as f32;
        let b = ((color >> 16) & 0xFF) as f32;

        let x0 = rect.left.max(0);
        let y0 = rect.top.max(0);
        let x1 = rect.right.min(self.width);
        let y1 = rect.bottom.min(self.height);

        for y in y0..y1 {
            for x in x0..x1 {
                let cov = coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                if cov <= 0.002 {
                    continue;
                }
                let offset = (y as isize * self.width as isize + x as isize) * 4;
                unsafe {
                    let p = self.bgra.offset(offset);
                    *p = blend(*p, b, cov);
                    *p.add(1) = blend(*p.add(1), g, cov);
                    *p.add(2) = blend(*p.add(2), r, cov);
                }
            }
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
        Self::with_family(size_px, bold, "Segoe UI Variable Text")
    }

    /// The icon font is registered for the process, so GDI can use it by name.
    pub fn with_family(size_px: i32, bold: bool, family: &str) -> Option<Self> {
        unsafe {
            let mut lf = LOGFONTW::default();
            lf.lfHeight = -size_px;
            lf.lfWeight = if bold { 600 } else { 400 };
            lf.lfCharSet = DEFAULT_CHARSET;
            lf.lfQuality = CLEARTYPE_QUALITY;
            lf.lfPitchAndFamily = (DEFAULT_PITCH.0 | VARIABLE_PITCH.0) as u8;
            let name: Vec<u16> = family.encode_utf16().take(31).collect();
            lf.lfFaceName[..name.len()].copy_from_slice(&name);

            let font = CreateFontIndirectW(&lf);
            if font.is_invalid() {
                return None;
            }
            Some(Self { font })
        }
    }

    /// Width and height of `text` in pixels, so callers can lay out a row
    /// instead of guessing from the character count.
    pub fn measure(&self, dc: HDC, text: &str) -> (i32, i32) {
        unsafe {
            let old = SelectObject(dc, self.font.into());
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
            let _ = SelectObject(dc, old);
            (size.cx, size.cy)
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
