//! Colour palette, one struct per theme.
//!
//! Warm darkroom palette: graphite surfaces, cream primary actions, one coral
//! accent. The light theme mirrors the same roles on warm paper.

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

    pub fn to_hex(self) -> u32 {
        let r = (self.r.clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (self.g.clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (self.b.clamp(0.0, 1.0) * 255.0).round() as u32;
        (r << 16) | (g << 8) | b
    }
}

/// Parse `#RRGGBB` (the leading `#` is optional).
pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Format an RGB value as `#RRGGBB`.
pub fn hex_string(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0x00FF_FFFF)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    /// Slightly lighter top of the panel's vertical wash.
    pub bg_top: Rgba,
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
    /// Cream (dark theme) or ink (light theme) filled main action.
    pub primary: Rgba,
    pub primary_hover: Rgba,
    pub on_primary: Rgba,
    /// Coral highlight for small accents, active switches and selections.
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub on_accent: Rgba,
    pub danger: Rgba,
    /// Small informational highlights.
    pub info: Rgba,
    pub is_dark: bool,
}

impl Palette {
    /// Replace the accent roles with a custom colour, deriving hover and
    /// readable on-accent tones from its brightness.
    pub fn with_accent(self, hex: u32) -> Self {
        let accent = Rgba::rgb(hex);
        let hover = if self.is_dark {
            accent.mix(Rgba::rgb(0xFFFFFF), 0.16)
        } else {
            accent.mix(Rgba::rgb(0x000000), 0.14)
        };
        let luminance = 0.299 * accent.r + 0.587 * accent.g + 0.114 * accent.b;
        let on_accent = if luminance > 0.60 {
            Rgba::rgb(0x23160F)
        } else {
            Rgba::rgb(0xFFF8EF)
        };
        Self {
            accent,
            accent_hover: hover,
            on_accent,
            ..self
        }
    }

    /// Replace the background with a top colour fading to black. Surfaces are
    /// tinted from the top colour, and a light theme switches to dark text so
    /// the gradient stays readable.
    pub fn with_background(self, hex: u32) -> Self {
        let top = Rgba::rgb(hex);
        let black = Rgba::rgb(0x000000);
        let white = Rgba::rgb(0xFFFFFF);
        let surface = top.mix(black, 0.10);
        let surface_hover = top.mix(white, 0.06);
        let surface_active = top.mix(white, 0.12);
        let base = if self.is_dark {
            self
        } else {
            Self {
                text: DARK.text,
                text_muted: DARK.text_muted,
                text_faint: DARK.text_faint,
                border: DARK.border,
                border_strong: DARK.border_strong,
                primary: DARK.primary,
                primary_hover: DARK.primary_hover,
                on_primary: DARK.on_primary,
                danger: DARK.danger,
                info: DARK.info,
                is_dark: true,
                ..self
            }
        };
        Self {
            bg: black,
            bg_top: top,
            surface,
            surface_hover,
            surface_active,
            ..base
        }
    }
}

pub const DARK: Palette = Palette {
    bg: Rgba::rgb(0x14110E),
    bg_top: Rgba::rgb(0x221E18),
    surface: Rgba::rgb(0x1E1A16),
    surface_hover: Rgba::rgb(0x28231D),
    surface_active: Rgba::rgb(0x342D24),
    border: Rgba::rgb(0xF4EADB).alpha(0.09),
    border_strong: Rgba::rgb(0xF4EADB).alpha(0.19),
    text: Rgba::rgb(0xF2EDE3),
    text_muted: Rgba::rgb(0xA1988A),
    text_faint: Rgba::rgb(0x766E62),
    primary: Rgba::rgb(0xEEE6D8),
    primary_hover: Rgba::rgb(0xF7F0E4),
    on_primary: Rgba::rgb(0x211B15),
    accent: Rgba::rgb(0xF08A5D),
    accent_hover: Rgba::rgb(0xF59C73),
    on_accent: Rgba::rgb(0x23160F),
    danger: Rgba::rgb(0xF06A4F),
    info: Rgba::rgb(0x7FB2D9),
    is_dark: true,
};

pub const LIGHT: Palette = Palette {
    // Warm paper tones, so the light theme is not a cold white sheet.
    bg: Rgba::rgb(0xF1EBE0),
    bg_top: Rgba::rgb(0xFAF6EE),
    surface: Rgba::rgb(0xE9E1D3),
    surface_hover: Rgba::rgb(0xE2D8C8),
    surface_active: Rgba::rgb(0xD9CEBC),
    border: Rgba::rgb(0x3D2E1E).alpha(0.11),
    border_strong: Rgba::rgb(0x3D2E1E).alpha(0.22),
    text: Rgba::rgb(0x1F1A14),
    text_muted: Rgba::rgb(0x6D6354),
    text_faint: Rgba::rgb(0x958979),
    primary: Rgba::rgb(0x1E1914),
    primary_hover: Rgba::rgb(0x30271E),
    on_primary: Rgba::rgb(0xFBF6ED),
    accent: Rgba::rgb(0xC9542B),
    accent_hover: Rgba::rgb(0xAE4321),
    on_accent: Rgba::rgb(0xFFF8EF),
    danger: Rgba::rgb(0xB3261E),
    info: Rgba::rgb(0x0B6BCB),
    is_dark: false,
};
