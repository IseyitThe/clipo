//! Tiny immediate-mode widget kit on top of the Direct2D renderer.
//!
//! Widgets draw themselves, register a hit rectangle, and animate their own
//! hover state. Clicks are resolved by the panel after painting, by looking up
//! the hit rectangle under the pointer.

use std::collections::HashMap;

use super::render::{Font, Rect, Renderer};
use crate::theme::{Palette, Rgba};

pub const TEXT_FAMILY: &str = crate::fonts::FAMILY;
pub const DISPLAY_FAMILY: &str = crate::fonts::FAMILY;

pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MiniGlyph {
    Record,
    Screen,
}

pub struct Anims {
    /// Keyed by a type name and a slot, so several rows of the same kind (the
    /// recent list) each keep their own hover value instead of sharing one.
    items: HashMap<(u32, &'static str), (f32, f32)>,
}

impl Anims {
    pub fn new() -> Self {
        Self {
            items: HashMap::new(),
        }
    }

    pub fn goal(&mut self, id: &'static str, goal: f32) -> f32 {
        self.goal_slot(0, id, goal)
    }

    pub fn goal_slot(&mut self, slot: u32, id: &'static str, goal: f32) -> f32 {
        let entry = self.items.entry((slot, id)).or_insert((goal, goal));
        entry.1 = goal;
        entry.0
    }

    /// Advance every animation. Returns true while anything is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        let speed = (dt * 18.0).clamp(0.0, 1.0);
        let mut moving = false;
        for (value, goal) in self.items.values_mut() {
            let delta = *goal - *value;
            if delta.abs() > 0.0015 {
                *value += delta * speed;
                moving = true;
            } else {
                *value = *goal;
            }
        }
        moving
    }
}

pub struct Ui<'a, H: Copy + Eq> {
    pub r: &'a mut Renderer,
    pub p: Palette,
    pub hits: &'a mut Vec<(H, Rect)>,
    pub anims: &'a mut Anims,
    pub mouse: (f32, f32),
    pub clip: Rect,
}

impl<H: Copy + Eq> Ui<'_, H> {
    pub fn hovered(&self, rect: Rect) -> bool {
        rect.contains(self.mouse.0, self.mouse.1)
    }

    /// Register a hit and animate hover towards 1 or 0.
    pub fn interact(&mut self, hit: H, key: &'static str, rect: Rect) -> (bool, f32) {
        self.interact_at(hit, key, 0, rect)
    }

    /// Like `interact`, but with a slot number so repeated rows keep separate
    /// hover animations while sharing one name.
    pub fn interact_at(
        &mut self,
        hit: H,
        key: &'static str,
        slot: u32,
        rect: Rect,
    ) -> (bool, f32) {
        let hovered = self.hovered(rect) && self.clip.contains(self.mouse.0, self.mouse.1);
        if self.clip.intersects(&rect) {
            self.hits.push((hit, rect));
        }
        let current = self
            .anims
            .goal_slot(slot, key, if hovered { 1.0 } else { 0.0 });
        (hovered, ease_out(current))
    }

    /// A horizontal slider, 0..=100. The whole rect is grabbable, which is
    /// why callers pass a row-height rect rather than the thin track.
    pub fn slider(&mut self, hit: H, key: &'static str, rect: Rect, value: u8) {
        let (_, t) = self.interact(hit, key, rect);
        let knob = 14.0;
        let track_h = 5.0;
        let left = rect.left + knob / 2.0;
        let width = (rect.width() - knob).max(1.0);
        let progress = (value as f32 / 100.0).clamp(0.0, 1.0);
        let center = rect.top + rect.height() / 2.0;

        let track = Rect::new(left, center - track_h / 2.0, width, track_h);
        self.r.fill_round(track, track_h / 2.0, self.p.surface_active);

        let filled = Rect::new(
            track.left,
            track.top,
            (width * progress).max(track_h),
            track_h,
        );
        self.r.fill_round(
            filled,
            track_h / 2.0,
            self.p.text_faint.mix(self.p.text_muted, t),
        );

        let knob_rect = Rect::new(
            left + width * progress - knob / 2.0,
            center - knob / 2.0,
            knob,
            knob,
        );
        self.r.fill_round(knob_rect, knob / 2.0, self.p.text);
    }

    pub fn text(&mut self, text: &str, font: Font, rect: Rect, color: Rgba) {
        self.r.text(text, font, rect, color);
    }

    pub fn text_centered(&mut self, text: &str, font: Font, rect: Rect, color: Rgba) {
        let (w, h) = self.r.measure(text, &font, rect.width() + 40.0);
        let x = rect.left + (rect.width() - w) / 2.0;
        let y = rect.top + (rect.height() - h) / 2.0;
        self.r
            .text(text, font, Rect::new(x, y, w.max(1.0), h.max(1.0)), color);
    }

    // -- surfaces -----------------------------------------------------------

    pub fn card(&mut self, rect: Rect, radius: f32) {
        self.r.fill_round(rect, radius, self.p.surface);
        self.r
            .stroke_round(rect.inset(0.5), (radius - 0.5).max(0.0), 1.0, self.p.border);
    }

    pub fn card_hover(&mut self, rect: Rect, radius: f32, t: f32) {
        let fill = self.p.surface.mix(self.p.surface_hover, t);
        let border = self.p.border.mix(self.p.border_strong, t);
        self.r.fill_round(rect, radius, fill);
        self.r
            .stroke_round(rect.inset(0.5), (radius - 0.5).max(0.0), 1.0, border);
    }

    // -- controls -----------------------------------------------------------

    /// Big clickable action card: icon tile, title, subtitle, optional key chip.
    pub fn action_card(
        &mut self,
        hit: H,
        key: &'static str,
        rect: Rect,
        title: &str,
        subtitle: &str,
        chip: Option<&str>,
        accent: bool,
    ) {
        let (_, t) = self.interact(hit, key, rect);
        let radius = 18.0;

        if accent {
            let base = self.p.surface.mix(self.p.surface_hover, 0.5 + t * 0.5);
            self.r.fill_round(rect, radius, base);
            self.r
                .stroke_round(rect.inset(0.5), (radius - 0.5).max(0.0), 1.0, self.p.border_strong);
        } else {
            self.card_hover(rect, radius, t);
        }

        let tile = rect.at(18.0, (rect.height() - 46.0) / 2.0, 46.0, 46.0);
        let tile_bg = if accent {
            self.p.accent
        } else {
            self.p.surface_active
        };
        self.r.fill_round(tile, 15.0, tile_bg);
        let glyph = if accent { self.p.on_accent } else { self.p.text };
        draw_crop_glyph(self.r, tile.inset(14.0), glyph);

        let text_x = 78.0;
        let chip_w = chip.map(|c| 14.0 + c.chars().count() as f32 * 7.2).unwrap_or(0.0);
        let title_w = (rect.width() - text_x - 18.0 - chip_w).max(60.0);
        let has_subtitle = !subtitle.is_empty();
        let title_y = if has_subtitle {
            20.0
        } else {
            (rect.height() - 20.0) / 2.0
        };

        self.r.text(
            title,
            Font::new(TEXT_FAMILY, 14.0).bold(),
            rect.at(text_x, title_y, title_w, 20.0),
            self.p.text,
        );
        if has_subtitle {
            self.r.text(
                subtitle,
                Font::new(TEXT_FAMILY, 11.5),
                rect.at(text_x, 42.0, title_w, 18.0),
                self.p.text_muted,
            );
        }

        if let Some(chip) = chip {
            let c = Rect::new(rect.right - 18.0 - chip_w, rect.top + 20.0, chip_w, 24.0);
            self.r.fill_round(c, 8.0, self.p.surface_active);
            self.text_centered(chip, Font::new(TEXT_FAMILY, 10.5), c, self.p.text_muted);
        }
    }

    /// Small square-ish card: icon tile on top, label under it.
    pub fn mini_card(
        &mut self,
        hit: H,
        key: &'static str,
        rect: Rect,
        title: &str,
        glyph: MiniGlyph,
        chip: Option<&str>,
    ) {
        let (_, t) = self.interact(hit, key, rect);
        self.card_hover(rect, 18.0, t);

        let tile = rect.at(14.0, 14.0, 34.0, 34.0);
        self.r.fill_round(tile, 11.0, self.p.surface_active);
        match glyph {
            MiniGlyph::Record => {
                self.r.fill_round(tile.at(11.0, 11.0, 12.0, 12.0), 6.0, self.p.text);
            }
            MiniGlyph::Screen => {
                let inner = tile.at(8.0, 10.0, 18.0, 13.0);
                self.r.stroke_round(inner, 3.0, 1.4, self.p.text);
                self.r.fill(
                    Rect::new(inner.left + 5.0, inner.bottom + 1.5, 8.0, 1.6),
                    self.p.text,
                );
            }
        }

        if let Some(chip) = chip {
            let w = 12.0 + chip.chars().count() as f32 * 6.6;
            let c = Rect::new(rect.right - 12.0 - w, rect.top + 12.0, w, 20.0);
            self.r.fill_round(c, 7.0, self.p.surface);
            self.text_centered(chip, Font::new(TEXT_FAMILY, 10.0), c, self.p.text_faint);
        }

        self.r.text(
            title,
            Font::new(TEXT_FAMILY, 12.5).bold(),
            rect.at(14.0, rect.height() - 30.0, rect.width() - 28.0, 18.0),
            self.p.text,
        );
    }

    /// Pill button. `primary` is the white-on-black button.
    pub fn button(
        &mut self,
        hit: H,
        key: &'static str,
        rect: Rect,
        label: &str,
        primary: bool,
    ) {
        let (_, t) = self.interact(hit, key, rect);
        let radius = rect.height() / 2.0;
        let (bg, fg) = if primary {
            (
                self.p.accent.mix(self.p.accent_hover, t * 0.7),
                self.p.on_accent,
            )
        } else {
            (self.p.surface.mix(self.p.surface_hover, t), self.p.text)
        };
        self.r.fill_round(rect, radius, bg);
        if !primary {
            self.r
                .stroke_round(rect.inset(0.5), (radius - 0.5).max(0.0), 1.0, self.p.border);
        }
        self.text_centered(label, Font::new(TEXT_FAMILY, 12.5).bold(), rect, fg);
    }

    /// iOS-style toggle. `hover_key` and `value_key` must be distinct statics.
    pub fn toggle(
        &mut self,
        hit: H,
        hover_key: &'static str,
        value_key: &'static str,
        rect: Rect,
        on: bool,
    ) {
        let (_, t) = self.interact(hit, hover_key, rect);
        let track = Rect::new(rect.left, rect.top + (rect.height() - 26.0) / 2.0, 46.0, 26.0);

        let track_color = if on {
            self.p.accent
        } else {
            self.p.surface_active.mix(self.p.surface_hover, t * 0.6)
        };
        self.r.fill_round(track, 13.0, track_color);
        if !on {
            self.r
                .stroke_round(track.inset(0.5), 12.5, 1.0, self.p.border);
        }

        let progress = self.anims.goal(value_key, if on { 1.0 } else { 0.0 });
        let knob_x = track.left + 4.0 + (track.width() - 26.0) * ease_out(progress);
        let knob = Rect::new(knob_x, track.top + 3.0, 20.0, 20.0);
        let knob_color = if on { self.p.on_accent } else { self.p.text_muted };
        self.r.fill_round(knob, 10.0, knob_color);
    }

    /// Segmented control. One hit id per segment.
    pub fn segmented(&mut self, hits: &[H], rect: Rect, labels: &[&str], selected: usize) {
        self.r.fill_round(rect, rect.height() / 2.0, self.p.surface);
        self.r.stroke_round(
            rect.inset(0.5),
            (rect.height() / 2.0 - 0.5).max(0.0),
            1.0,
            self.p.border,
        );

        let seg_w = rect.width() / labels.len() as f32;
        for (i, label) in labels.iter().enumerate() {
            let seg = Rect::new(rect.left + seg_w * i as f32, rect.top, seg_w, rect.height());
            let hovered = self.hovered(seg);
            if let Some(hit) = hits.get(i) {
                self.hits.push((*hit, seg));
            }
            if i == selected {
                let inner = seg.inset(3.0);
                self.r
                    .fill_round(inner, inner.height() / 2.0, self.p.surface_active);
            }
            let color = if i == selected {
                self.p.text
            } else if hovered {
                self.p.text_muted
            } else {
                self.p.text_faint
            };
            self.text_centered(label, Font::new(TEXT_FAMILY, 11.5), seg, color);
        }
    }

    pub fn chip(&mut self, rect: Rect, text: &str, active: bool) {
        let (bg, fg) = if active {
            (self.p.text, self.p.on_accent)
        } else {
            (self.p.surface_active, self.p.text_muted)
        };
        self.r.fill_round(rect, 7.0, bg);
        self.text_centered(text, Font::new(TEXT_FAMILY, 10.5), rect, fg);
    }

    pub fn section_label(&mut self, rect: Rect, text: &str) {
        self.r.text(
            text,
            Font::new(TEXT_FAMILY, 10.5).bold(),
            rect,
            self.p.text_faint,
        );
    }

    pub fn divider(&mut self, x: f32, y: f32, w: f32) {
        self.r.fill(Rect::new(x, y, w, 1.0), self.p.border);
    }

    pub fn glyph_button(&mut self, hit: H, key: &'static str, rect: Rect, icon: &str) {
        let (_, t) = self.interact(hit, key, rect);
        if t > 0.01 {
            self.r.fill_round(
                rect,
                rect.height() / 2.0,
                self.p.surface_hover.mix(self.p.surface_active, t),
            );
        }
        let color = self.p.text_muted.mix(self.p.text, t);
        self.r.icon(icon, rect, 16.0, color);
    }
}

fn draw_crop_glyph(r: &mut Renderer, box_: Rect, color: Rgba) {
    let t = 1.8;
    let arm = 6.5;
    r.fill(Rect::new(box_.left, box_.top, arm, t), color);
    r.fill(Rect::new(box_.left, box_.top, t, arm), color);
    r.fill(Rect::new(box_.right - arm, box_.top, arm, t), color);
    r.fill(Rect::new(box_.right - t, box_.top, t, arm), color);
    r.fill(Rect::new(box_.left, box_.bottom - t, arm, t), color);
    r.fill(Rect::new(box_.left, box_.bottom - arm, t, arm), color);
    r.fill(Rect::new(box_.right - arm, box_.bottom - t, arm, t), color);
    r.fill(Rect::new(box_.right - t, box_.bottom - arm, t, arm), color);
    r.fill_round(box_.at(6.5, 6.5, 5.0, 5.0), 2.5, color);
}
