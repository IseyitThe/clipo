//! Thin Direct2D + DirectWrite wrapper.
//!
//! Everything the UI needs: one render target, cached solid brushes, cached text
//! formats, clipping, image loading, and a handful of primitives. Kept
//! deliberately small so the widget code above it reads like drawing code, not
//! COM plumbing.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{HSTRING, Interface, Result};

use crate::theme::Rgba;

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub const fn new(left: f32, top: f32, width: f32, height: f32) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    /// Place a rect of `width`x`height` at an offset from this rect's origin.
    pub fn at(&self, x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::new(self.left + x, self.top + y, width, height)
    }

    pub fn inset(&self, by: f32) -> Self {
        Self {
            left: self.left + by,
            top: self.top + by,
            right: self.right - by,
            bottom: self.bottom - by,
        }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn center(&self) -> (f32, f32) {
        ((self.left + self.right) / 2.0, (self.top + self.bottom) / 2.0)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }

    pub fn to_d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    pub fn to_win32(&self) -> RECT {
        RECT {
            left: self.left as i32,
            top: self.top as i32,
            right: self.right as i32,
            bottom: self.bottom as i32,
        }
    }
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
pub struct Font {
    pub family: &'static str,
    pub size: f32,
    pub bold: bool,
    pub wrap: bool,
}

impl Font {
    pub const fn new(family: &'static str, size: f32) -> Self {
        Self {
            family,
            size,
            bold: false,
            wrap: false,
        }
    }

    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub const fn wrapped(mut self) -> Self {
        self.wrap = true;
        self
    }

    fn weight(&self) -> DWRITE_FONT_WEIGHT {
        if self.bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        }
    }
}

// ---------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------

pub struct Renderer {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1HwndRenderTarget,
    brushes: Vec<(Rgba, ID2D1SolidColorBrush)>,
    formats: Vec<(Font, IDWriteTextFormat)>,
    size: (u32, u32),
}

impl Renderer {
    pub unsafe fn new(hwnd: HWND) -> Result<Self> {
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 0.0,
            dpiY: 0.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };

        let mut rc = RECT::default();
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc)? };
        let size = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);

        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: size.0.max(1),
                height: size.1.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };

        let target = unsafe {
            factory.CreateHwndRenderTarget(&props as *const _, &hwnd_props as *const _)?
        };

        Ok(Self {
            factory,
            dwrite,
            target,
            brushes: Vec::new(),
            formats: Vec::new(),
            size,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn set_dpi(&self, dpi: f32) {
        unsafe {
            let _ = self.target.SetDpi(dpi, dpi);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.size = (width, height);
        let size = D2D_SIZE_U { width, height };
        unsafe {
            let _ = self.target.Resize(&size as *const _);
        }
    }

    pub fn begin(&self) {
        unsafe { self.target.BeginDraw() };
    }

    pub fn end(&self) {
        unsafe {
            let _ = self.target.EndDraw(None, None);
        }
    }

    pub fn clear(&self, color: Rgba) {
        let c = color.d2d();
        unsafe {
            let _ = self.target.Clear(Some(&c as *const _));
        }
    }

    fn brush(&mut self, color: Rgba) -> ID2D1SolidColorBrush {
        if let Some((_, b)) = self.brushes.iter().find(|(c, _)| *c == color) {
            return b.clone();
        }
        let c = color.d2d();
        let brush = unsafe { self.target.CreateSolidColorBrush(&c as *const _, None) }
            .expect("solid brush");
        self.brushes.push((color, brush.clone()));
        brush
    }

    pub fn fill(&mut self, rect: Rect, color: Rgba) {
        let b = self.brush(color);
        let r = rect.to_d2d();
        unsafe { self.target.FillRectangle(&r as *const _, &b) };
    }

    pub fn fill_round(&mut self, rect: Rect, radius: f32, color: Rgba) {
        let b = self.brush(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe { self.target.FillRoundedRectangle(&rr as *const _, &b) };
    }

    pub fn stroke_round(&mut self, rect: Rect, radius: f32, width: f32, color: Rgba) {
        let b = self.brush(color);
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.target.DrawRoundedRectangle(
                &rr as *const _,
                &b,
                width,
                None as Option<&ID2D1StrokeStyle>,
            )
        };
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgba) {
        // Axis-aligned only; that is all the UI needs.
        if (y1 - y2).abs() < 0.01 {
            self.fill(Rect::new(x1.min(x2), y1, (x2 - x1).abs(), width), color);
        } else if (x1 - x2).abs() < 0.01 {
            self.fill(Rect::new(x1, y1.min(y2), width, (y2 - y1).abs()), color);
        }
    }

    fn format(&mut self, font: &Font) -> IDWriteTextFormat {
        if let Some((_, f)) = self.formats.iter().find(|(k, _)| k == font) {
            return f.clone();
        }
        let format: IDWriteTextFormat = unsafe {
            self.dwrite
                .CreateTextFormat(
                    &HSTRING::from(font.family),
                    None,
                    font.weight(),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    font.size,
                    &HSTRING::from("en-us"),
                )
                .expect("text format")
        };
        unsafe {
            let _ = format.SetWordWrapping(if font.wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        }
        self.formats.push((font.clone(), format.clone()));
        format
    }

    pub fn text(&mut self, text: &str, font: Font, rect: Rect, color: Rgba) {
        let format = self.format(&font);
        let brush = self.brush(color);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let r = rect.to_d2d();
        unsafe {
            self.target.DrawText(
                &utf16,
                &format,
                &r as *const _,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// Measure text without drawing, using the same format cache.
    pub fn measure(&mut self, text: &str, font: &Font, max_width: f32) -> (f32, f32) {
        let format = self.format(font);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) =
            (unsafe { self.dwrite.CreateTextLayout(&utf16, &format, max_width, f32::MAX) })
        else {
            return (0.0, 0.0);
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            if layout.GetMetrics(&mut metrics).is_err() {
                return (0.0, 0.0);
            }
        }
        (metrics.widthIncludingTrailingWhitespace, metrics.height)
    }

    pub fn push_clip(&self, rect: Rect) {
        let r = rect.to_d2d();
        unsafe {
            self.target
                .PushAxisAlignedClip(&r as *const _, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
        };
    }

    pub fn pop_clip(&self) {
        unsafe { self.target.PopAxisAlignedClip() };
    }

    /// Clip subsequent drawing to a rounded rectangle. Returns false when the
    /// layer could not be pushed, in which case nothing needs popping.
    pub fn push_round_clip(&self, rect: Rect, radius: f32) -> bool {
        let rr = D2D1_ROUNDED_RECT {
            rect: rect.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        let Ok(rounded) = (unsafe { self.factory.CreateRoundedRectangleGeometry(&rr) }) else {
            return false;
        };
        let Ok(geometry) = rounded.cast::<ID2D1Geometry>() else {
            return false;
        };
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: rect.to_d2d(),
            geometricMask: std::mem::ManuallyDrop::new(Some(geometry)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            ..Default::default()
        };
        unsafe {
            let _ = self.target.PushLayer(&params, None);
        }
        true
    }

    pub fn pop_layer(&self) {
        unsafe {
            let _ = self.target.PopLayer();
        }
    }

    /// Decode a PNG and upload it as a D2D bitmap.
    pub fn load_image(&self, path: &str) -> Option<ID2D1Bitmap> {
        let file = std::fs::File::open(path).ok()?;
        let decoder = png::Decoder::new(std::io::BufReader::new(file));
        let mut reader = decoder.read_info().ok()?;
        let mut buffer = vec![0u8; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buffer).ok()?;
        let width = info.width;
        let height = info.height;
        let src = &buffer[..info.buffer_size()];

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        match info.color_type {
            png::ColorType::Rgba => {
                for i in 0..(width * height) as usize {
                    bgra[i * 4] = src[i * 4 + 2];
                    bgra[i * 4 + 1] = src[i * 4 + 1];
                    bgra[i * 4 + 2] = src[i * 4];
                    bgra[i * 4 + 3] = src[i * 4 + 3];
                }
            }
            png::ColorType::Rgb => {
                for i in 0..(width * height) as usize {
                    bgra[i * 4] = src[i * 3 + 2];
                    bgra[i * 4 + 1] = src[i * 3 + 1];
                    bgra[i * 4 + 2] = src[i * 3];
                    bgra[i * 4 + 3] = 255;
                }
            }
            _ => return None,
        }

        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            self.target
                .CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(bgra.as_ptr() as *const core::ffi::c_void),
                    width * 4,
                    &props as *const _,
                )
                .ok()
        }
    }

    pub fn bitmap(&self, bitmap: &ID2D1Bitmap, dest: Rect) {
        let r = dest.to_d2d();
        unsafe {
            self.target.DrawBitmap(
                bitmap,
                Some(&r as *const _),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }
}
