//! Colour palette, one struct per theme.
//!
//! Dark is the primary look: true black background, monochrome controls, a
//! single white accent. Light mirrors it.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[derive(Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a: 1.0,
        }
    }

    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
            a: self.a + (other.a - self.a) * t,
        }
    }

    pub fn scale(self, factor: f32) -> Self {
        Self {
            r: self.r * factor,
            g: self.g * factor,
            b: self.b * factor,
            a: self.a,
        }
    }

    pub const fn transparent() -> Self {
        Self {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }
    }

    pub fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub surface_active: Rgba,
    /// Translucent hairline.
    pub border: Rgba,
    /// Slightly stronger border, for focused controls.
    pub border_strong: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub on_accent: Rgba,
    pub danger: Rgba,
    /// Small informational highlights.
    pub info: Rgba,
    pub is_dark: bool,
}

pub const DARK: Palette = Palette {
    bg: Rgba::rgb(0x000000),
    surface: Rgba::rgb(0x0A0A0A),
    surface_hover: Rgba::rgb(0x151515),
    surface_active: Rgba::rgb(0x1F1F1F),
    border: Rgba::rgb(0xFFFFFF).alpha(0.09),
    border_strong: Rgba::rgb(0xFFFFFF).alpha(0.18),
    text: Rgba::rgb(0xFAFAFA),
    text_muted: Rgba::rgb(0xA1A1AA),
    text_faint: Rgba::rgb(0x6E6E78),
    accent: Rgba::rgb(0xFFFFFF),
    accent_hover: Rgba::rgb(0xE5E5E5),
    on_accent: Rgba::rgb(0x0A0A0A),
    danger: Rgba::rgb(0xFF6B6B),
    info: Rgba::rgb(0x3291FF),
    is_dark: true,
};

pub const LIGHT: Palette = Palette {
    // Warm paper tones, so the light theme is not a cold white sheet.
    bg: Rgba::rgb(0xFAF8F5),
    surface: Rgba::rgb(0xF5F1EA),
    surface_hover: Rgba::rgb(0xEDE7DE),
    surface_active: Rgba::rgb(0xE3DCD1),
    border: Rgba::rgb(0x3D2E1E).alpha(0.10),
    border_strong: Rgba::rgb(0x3D2E1E).alpha(0.20),
    text: Rgba::rgb(0x1F1A15),
    text_muted: Rgba::rgb(0x5C5348),
    text_faint: Rgba::rgb(0x8C8175),
    accent: Rgba::rgb(0x1F1A15),
    accent_hover: Rgba::rgb(0x3A2F26),
    on_accent: Rgba::rgb(0xFAF8F5),
    danger: Rgba::rgb(0xB3261E),
    info: Rgba::rgb(0x0B6BCB),
    is_dark: false,
};
