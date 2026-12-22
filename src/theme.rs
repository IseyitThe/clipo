//! Colour palette: warm graphite surfaces, cream primary actions, one coral
//! accent. Accent and background settings override individual roles.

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

    /// Composite this color over an opaque background.
    pub fn over(self, background: Self) -> Self {
        let a = self.a.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        let out_a = a + background.a * inv;
        if out_a <= 0.0 {
            return Self::transparent();
        }
        Self {
            r: (self.r * a + background.r * background.a * inv) / out_a,
            g: (self.g * a + background.g * background.a * inv) / out_a,
            b: (self.b * a + background.b * background.a * inv) / out_a,
            a: out_a,
        }
    }

    /// Convert to a GDI COLORREF (`0x00BBGGRR`). Alpha is ignored; flatten
    /// translucent roles first with `over` when drawing through GDI.
    pub fn to_gdi(self) -> u32 {
        let hex = self.to_hex();
        let r = hex & 0xFF;
        let g = (hex >> 8) & 0xFF;
        let b = (hex >> 16) & 0xFF;
        r | (g << 8) | (b << 16)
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
    /// Cream filled main action.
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
}

/// Roles for floating bars and GDI overlays, matching the panel's warm
/// graphite look. Translucent borders are flattened over the bar surface so
/// the same values work in GDI (which has no alpha) and Direct2D.
#[derive(Clone, Copy)]
pub struct BarPalette {
    pub bg: Rgba,
    pub hover: Rgba,
    pub active: Rgba,
    pub border: Rgba,
    pub border_soft: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub on_accent: Rgba,
}

impl Palette {
    pub fn bar(self) -> BarPalette {
        let bg = self.surface;
        let border_soft = self.border.mix(self.border_strong, 0.35).over(bg);
        BarPalette {
            bg,
            hover: self.surface_hover,
            active: self.surface_active,
            border: self.border_strong.over(bg),
            border_soft,
            text: self.text,
            muted: self.text_muted,
            faint: self.text_faint,
            accent: self.accent,
            accent_hover: self.accent_hover,
            on_accent: self.on_accent,
        }
    }

    /// Replace the accent roles with a custom colour, deriving hover and
    /// readable on-accent tones from its brightness.
    pub fn with_accent(self, hex: u32) -> Self {
        let accent = Rgba::rgb(hex);
        let hover = accent.mix(Rgba::rgb(0xFFFFFF), 0.16);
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
    /// tinted from the top colour.
    pub fn with_background(self, hex: u32) -> Self {
        let top = Rgba::rgb(hex);
        let black = Rgba::rgb(0x000000);
        let white = Rgba::rgb(0xFFFFFF);
        Self {
            bg: black,
            bg_top: top,
            surface: top.mix(black, 0.10),
            surface_hover: top.mix(white, 0.06),
            surface_active: top.mix(white, 0.12),
            ..self
        }
    }
}

pub const BASE: Palette = Palette {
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
};
