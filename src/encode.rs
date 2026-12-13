//! PNG encoding. Kept in one place so the rest of the app only deals with
//! [`Frame`].

use std::path::Path;

use crate::capture::Frame;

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

pub fn save_png(frame: &Frame, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png_bytes(frame))
}
