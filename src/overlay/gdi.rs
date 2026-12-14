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

// -- cursor ----------------------------------------------------------------

thread_local! {
    /// The pen cursor, built once. Windows keeps the handle for the life of
    /// the process, so there is no reason to make another.
    static PEN_CURSOR: std::cell::Cell<Option<windows::Win32::UI::WindowsAndMessaging::HCURSOR>> =
        const { std::cell::Cell::new(None) };
}

/// A pencil cursor that matches the toolbar icon: white glyph, dark rim so it
/// reads on both bright and dark pixels, hotspot on the tip.
pub fn pen_cursor() -> Option<windows::Win32::UI::WindowsAndMessaging::HCURSOR> {
    use windows::Win32::UI::WindowsAndMessaging::HCURSOR;
    PEN_CURSOR.with(|slot| {
        if let Some(cursor) = slot.get() {
            return Some(cursor);
        }
        let cursor: HCURSOR = build_pen_cursor()?;
        slot.set(Some(cursor));
        Some(cursor)
    })
}

fn build_pen_cursor() -> Option<windows::Win32::UI::WindowsAndMessaging::HCURSOR> {
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HCURSOR, HICON, ICONINFO};

    const SIZE: i32 = 32;
    let count = (SIZE * SIZE) as usize;

    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE,
                biHeight: -SIZE,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(color.into());
            return None;
        }

        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, color.into());
        let glyph = crate::icons::glyph("pencil")?;
        // Lucide is a stroke font, so one pass leaves a hollow outline at this
        // size. Two by two passes close the body into a solid pencil.
        let font = Text::with_family(24, true, crate::icons::FAMILY)?;
        let text = glyph.to_string();
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 0), (0, 2)] {
            font.draw(
                dc,
                &text,
                RECT {
                    left: dx,
                    top: dy,
                    right: SIZE + dx,
                    bottom: SIZE + dy,
                },
                0x00FF_FFFF,
                true,
            );
        }
        let _ = SelectObject(dc, old);
        let _ = DeleteDC(dc);

        // GDI leaves alpha at zero: turn the glyph's brightness into coverage,
        // then add a rim one pixel out so the cursor stays visible on white.
        let px = bits as *mut u8;
        let mut coverage = vec![0u8; count];
        for i in 0..count {
            let p = px.add(i * 4);
            coverage[i] = (*p).max(*p.add(1)).max(*p.add(2));
        }
        let mut outline = vec![false; count];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = (y * SIZE + x) as usize;
                if coverage[i] > 10 {
                    continue;
                }
                let solid = |dx: i32, dy: i32| {
                    let nx = x + dx;
                    let ny = y + dy;
                    nx >= 0
                        && ny >= 0
                        && nx < SIZE
                        && ny < SIZE
                        && coverage[(ny * SIZE + nx) as usize] > 40
                };
                outline[i] = solid(1, 0) || solid(-1, 0) || solid(0, 1) || solid(0, -1);
            }
        }
        let mut tip = (2_i32, SIZE - 6);
        let mut best = i32::MIN;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = (y * SIZE + x) as usize;
                if coverage[i] > 40 && y - x > best {
                    best = y - x;
                    tip = (x, y);
                }
            }
        }
        for i in 0..count {
            let p = px.add(i * 4);
            let c = coverage[i];
            if c > 0 {
                // Icon bitmaps take straight alpha, not premultiplied.
                *p = 255;
                *p.add(1) = 255;
                *p.add(2) = 255;
                *p.add(3) = c;
            } else if outline[i] {
                *p = 0;
                *p.add(1) = 0;
                *p.add(2) = 0;
                *p.add(3) = 120;
            } else {
                *p = 0;
                *p.add(1) = 0;
                *p.add(2) = 0;
                *p.add(3) = 0;
            }
        }


        let mask = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let icon = ICONINFO {
            fIcon: false.into(),
            xHotspot: tip.0 as u32,
            yHotspot: tip.1 as u32,
            hbmMask: mask,
            hbmColor: color,
        };
        let created: HICON = CreateIconIndirect(&icon).ok()?;
        let cursor = HCURSOR(created.0);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        Some(cursor)
    }
}