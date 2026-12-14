//! Image encoding. Kept in one place so the rest of the app only deals with
//! [`Frame`].

use std::path::Path;

use crate::capture::Frame;
use crate::storage::ImageFormat;

pub fn png_bytes(frame: &Frame) -> Vec<u8> {
    // PNG wants RGBA, the capture is BGRA.
    let mut rgba = Vec::with_capacity(frame.bgra.len());
    for px in frame.bgra.chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        // Colour-managed viewers then know the colours are sRGB instead of
        // guessing.
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        if let Ok(mut writer) = encoder.write_header() {
            let _ = writer.write_image_data(&rgba);
        }
    }
    out
}

/// JPEG is lossy, so screenshots get small fast; the quality slider decides how
/// much detail survives.
pub fn jpeg_bytes(frame: &Frame, quality: u8) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(frame.bgra.len() / 4 * 3);
    for px in frame.bgra.chunks_exact(4) {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }

    let mut out = Vec::new();
    let quality = quality.clamp(1, 100);
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    let _ = encoder.encode(
        &rgb,
        frame.width as u16,
        frame.height as u16,
        jpeg_encoder::ColorType::Rgb,
    );
    out
}

/// Encode and write in one step, in the format the user picked. WebP and BMP
/// are in the settings model but have no encoder yet, so they fall back to PNG
/// rather than writing something the extension lies about.
pub fn save(
    frame: &Frame,
    path: &Path,
    format: ImageFormat,
    quality: u8,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = match format {
        ImageFormat::Jpeg => jpeg_bytes(frame, quality),
        _ => png_bytes(frame),
    };
    std::fs::write(path, bytes)
}

pub fn save_png(frame: &Frame, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png_bytes(frame))
}
