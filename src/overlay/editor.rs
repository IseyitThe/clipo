//! The quick editor: annotation shapes drawn over a chosen area, plus the small
//! toolbar that picks the tool and the colour.
//!
//! Shapes are kept in canvas-local pixels, and the canvas holds the area itself,
//! so the annotated result is just the canvas when the user confirms.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::HDC;

use super::gdi::{self, Surface};
use crate::capture::{self, Frame};
use crate::monitor::{Monitor, RectI};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pen,
    Arrow,
    Rect,
}

/// Red first, and the default.
pub const DEFAULT_COLOR: u32 = 0x00_4D_4D_FF;

/// The colours offered, as 0x00BBGGRR in GDI order.
pub const PALETTE: [u32; 5] = [
    0x00_4D_4D_FF, // red
    0x00_4D_C2_FF, // amber
    0x00_4D_D9_4D, // green
    0x00_FF_A3_4D, // blue
    0x00_FF_FF_FF, // white
];

pub struct Shape {
    pub tool: Tool,
    pub color: u32,
    pub points: Vec<(i32, i32)>,
}

pub struct Editor {
    /// The area as captured, kept so undo can start over.
    source: Frame,
    pub canvas: Surface,
    /// Top-left of the area in virtual-desktop coordinates.
    pub origin: (i32, i32),
    pub size: (i32, i32),
    pub shapes: Vec<Shape>,
    pub tool: Tool,
    pub color: u32,
    /// The shape being dragged, not yet baked into the canvas.
    pub current: Option<Shape>,
    pub scale: f32,
}

impl Editor {
    pub fn new(rect: RectI, monitors: &[Monitor], frames: &[Frame]) -> Option<Self> {
        let source = capture::stitch(&rect, monitors, frames)?;
        let canvas = Surface::from_frame(&source, None)?;
        let scale = monitors
            .iter()
            .find(|m| m.rect.contains(rect.x, rect.y))
            .map(|m| (m.dpi as f32 / 96.0).clamp(1.0, 3.0))
            .unwrap_or(1.0);
        Some(Self {
            source,
            canvas,
            origin: (rect.x, rect.y),
            size: (rect.w, rect.h),
            shapes: Vec::new(),
            tool: Tool::Pen,
            color: DEFAULT_COLOR,
            current: None,
            scale,
        })
    }

    pub fn rect(&self) -> RectI {
        RectI {
            x: self.origin.0,
            y: self.origin.1,
            w: self.size.0,
            h: self.size.1,
        }
    }

    pub fn stroke_width(&self) -> f32 {
        3.0 * self.scale
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.origin.0
            && y >= self.origin.1
            && x < self.origin.0 + self.size.0
            && y < self.origin.1 + self.size.1
    }

    /// Start a shape at a virtual-desktop point.
    pub fn begin(&mut self, x: i32, y: i32) {
        let point = self.local(x, y);
        self.current = Some(Shape {
            tool: self.tool,
            color: self.color,
            points: vec![point],
        });
    }

    /// Extend the shape being dragged.
    pub fn drag(&mut self, x: i32, y: i32) {
        let point = self.local(x, y);
        if let Some(shape) = self.current.as_mut() {
            match shape.tool {
                // Freehand keeps every point.
                Tool::Pen => shape.points.push(point),
                _ => {
                    if shape.points.len() < 2 {
                        shape.points.push(point);
                    } else {
                        shape.points[1] = point;
                    }
                }
            }
        }
    }

    fn local(&self, x: i32, y: i32) -> (i32, i32) {
        (
            (x - self.origin.0).clamp(0, self.size.0),
            (y - self.origin.1).clamp(0, self.size.1),
        )
    }

    /// Bake the shape being dragged into the canvas.
    pub fn commit(&mut self) {
        let Some(shape) = self.current.take() else {
            return;
        };
        let real = match shape.tool {
            Tool::Pen => shape.points.len() > 1,
            _ => shape.points.len() == 2,
        };
        if !real {
            return;
        }
        draw_shape(&self.canvas, &shape, self.stroke_width());
        self.shapes.push(shape);
    }

    /// Forget the newest shape and repaint from the captured pixels.
    pub fn undo(&mut self) {
        if self.shapes.pop().is_none() || !self.repaint() {
            return;
        }
    }

    /// Redraw the canvas from the source frame and every remaining shape.
    fn repaint(&mut self) -> bool {
        let len = (self.size.0 * self.size.1 * 4) as usize;
        if self.source.bgra.len() < len || self.canvas.bgra.is_null() {
            return false;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(self.source.bgra.as_ptr(), self.canvas.bgra, len);
        }
        let width = self.stroke_width();
        for shape in &self.shapes {
            draw_shape(&self.canvas, shape, width);
        }
        true
    }

    /// The annotated area, ready to copy and save.
    pub fn to_frame(&self) -> Frame {
        let len = (self.size.0 * self.size.1 * 4) as usize;
        let mut bgra = vec![0u8; len];
        unsafe {
            if !self.canvas.bgra.is_null() {
                std::ptr::copy_nonoverlapping(self.canvas.bgra, bgra.as_mut_ptr(), len);
            }
        }
        // GDI leaves alpha at zero; a screenshot is opaque.
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Frame {
            width: self.size.0 as u32,
            height: self.size.1 as u32,
            bgra,
        }
    }
}

/// Draw one shape into a surface, in canvas-local coordinates.
pub fn draw_shape(surface: &Surface, shape: &Shape, width: f32) {
    if shape.points.len() < 2 {
        return;
    }
    let points: Vec<(f32, f32)> = shape
        .points
        .iter()
        .map(|(x, y)| (*x as f32, *y as f32))
        .collect();

    match shape.tool {
        Tool::Pen => surface.stroke(&points, width, shape.color),
        Tool::Arrow => {
            let (x0, y0) = points[0];
            let (x1, y1) = points[1];
            let (dx, dy) = (x1 - x0, y1 - y0);
            let length = (dx * dx + dy * dy).sqrt().max(1.0);
            let (ux, uy) = (dx / length, dy / length);
            let (px, py) = (-uy, ux);

            // An open head: two equal barbs meeting at the tip. The shaft stops
            // a hair short so the point stays one clean corner.
            let head = (width * 5.0).max(16.0).min(length * 0.8);
            let (sin, cos) = 38.0_f32.to_radians().sin_cos();
            let shaft_end = (x1 - ux * width * 0.4, y1 - uy * width * 0.4);
            surface.stroke(&[(x0, y0), shaft_end], width, shape.color);
            for side in [1.0_f32, -1.0] {
                let bx = x1 - ux * head * cos + px * head * sin * side;
                let by = y1 - uy * head * cos + py * head * sin * side;
                surface.stroke(&[(x1, y1), (bx, by)], width, shape.color);
            }
        }
        Tool::Rect => {
            let (x0, y0) = points[0];
            let (x1, y1) = points[1];
            let (left, top) = (x0.min(x1), y0.min(y1));
            let (right, bottom) = (x0.max(x1), y0.max(y1));
            surface.stroke(
                &[
                    (left, top),
                    (right, top),
                    (right, bottom),
                    (left, bottom),
                    (left, top),
                ],
                width,
                shape.color,
            );
        }
    }
}
/// Where the toolbar sits and what is inside it.
pub struct Layout {
    pub bar: RECT,
    pub tools: [(Tool, RECT); 3],
    pub colors: [RECT; 5],
    pub confirm: RECT,
}

pub fn layout(selection: RectI, scale: f32, monitor: RectI) -> Layout {
    let px = |v: f32| (v * scale).round() as i32;
    let button = px(28.0);
    let gap = px(4.0);
    let pad = px(7.0);
    let dot = px(16.0);
    let dot_gap = px(7.0);
    let section = px(10.0);

    let width = pad * 2
        + button * 3
        + gap * 2
        + dot * 5
        + dot_gap * 4
        + section * 2
        + gap * 2
        + button;
    let height = pad * 2 + button;

    let mut left = selection.x + (selection.w - width) / 2;
    let mut top = selection.y - height - px(10.0);
    if top < monitor.y + px(4.0) {
        // No room above: sit just inside the top of the selection.
        top = selection.y + px(6.0);
    }
    left = left.clamp(
        monitor.x + px(4.0),
        (monitor.right() - width - px(4.0)).max(monitor.x),
    );

    let bar = RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };

    let row = top + pad;
    let mut x = left + pad;
    let mut tools = [(Tool::Pen, RECT::default()); 3];
    for (slot, tool) in tools.iter_mut().zip([Tool::Pen, Tool::Arrow, Tool::Rect]) {
        *slot = (
            tool,
            RECT {
                left: x,
                top: row,
                right: x + button,
                bottom: row + button,
            },
        );
        x += button + gap;
    }

    x += section - gap;
    let dot_top = row + (button - dot) / 2;
    let mut colors = [RECT::default(); 5];
    for rect in colors.iter_mut() {
        *rect = RECT {
            left: x,
            top: dot_top,
            right: x + dot,
            bottom: dot_top + dot,
        };
        x += dot + dot_gap;
    }

    x += section;
    let confirm = RECT {
        left: x,
        top: row,
        right: x + button,
        bottom: row + button,
    };

    Layout {
        bar,
        tools,
        colors,
        confirm,
    }
}

pub enum ToolbarHit {
    Tool(Tool),
    Color(u32),
    Confirm,
}

pub fn hit_test(layout: &Layout, x: i32, y: i32) -> Option<ToolbarHit> {
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    for (tool, rect) in &layout.tools {
        if inside(rect) {
            return Some(ToolbarHit::Tool(*tool));
        }
    }
    for (rect, swatch) in layout.colors.iter().zip(PALETTE) {
        if inside(rect) {
            return Some(ToolbarHit::Color(swatch));
        }
    }
    if inside(&layout.confirm) {
        return Some(ToolbarHit::Confirm);
    }
    None
}

/// Paint the toolbar into an overlay's back buffer.
pub fn draw_toolbar(
    surface: &Surface,
    dc: HDC,
    layout: &Layout,
    tool: Tool,
    color: u32,
    icon: &gdi::Text,
) {
    const BAR: u32 = 0x00_1A_1A_1F;
    const EDGE: u32 = 0x00_3A_3A44;
    const ACTIVE: u32 = 0x00_32_323A;
    const ICON: u32 = 0x00_F2_F2F5;
    const ICON_DIM: u32 = 0x00_A8_A8_B2;

    surface.fill_round_aa(layout.bar, BAR, 12.0);
    gdi::frame_rect(
        dc,
        RECT {
            left: layout.bar.left,
            top: layout.bar.top,
            right: layout.bar.right,
            bottom: layout.bar.bottom,
        },
        EDGE,
        1,
    );

    for (slot, rect) in &layout.tools {
        let active = *slot == tool;
        if active {
            surface.fill_round_aa(*rect, ACTIVE, 8.0);
        }
        let name = match slot {
            Tool::Pen => "pencil",
            Tool::Arrow => "arrow-up-right",
            Tool::Rect => "square",
        };
        if let Some(glyph) = crate::icons::glyph(name) {
            let text = glyph.to_string();
            let (w, h) = icon.measure(dc, &text);
            let x = rect.left + ((rect.right - rect.left) - w) / 2;
            let y = rect.top + ((rect.bottom - rect.top) - h) / 2;
            icon.draw(
                dc,
                &text,
                RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                if active { ICON } else { ICON_DIM },
                false,
            );
        }
    }

    for (rect, swatch) in layout.colors.iter().zip(PALETTE) {
        if swatch == color {
            let ring = RECT {
                left: rect.left - 3,
                top: rect.top - 3,
                right: rect.right + 3,
                bottom: rect.bottom + 3,
            };
            surface.fill_round_aa(ring, 0x00_FF_FF_FF, (ring.right - ring.left) as f32 / 2.0);
        }
        surface.fill_round_aa(*rect, swatch, (rect.right - rect.left) as f32 / 2.0);
    }

    if let Some(glyph) = crate::icons::glyph("check") {
        let text = glyph.to_string();
        let (w, h) = icon.measure(dc, &text);
        let x = layout.confirm.left + ((layout.confirm.right - layout.confirm.left) - w) / 2;
        let y = layout.confirm.top + ((layout.confirm.bottom - layout.confirm.top) - h) / 2;
        icon.draw(
            dc,
            &text,
            RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            0x00_4D_D9_4D,
            false,
        );
    }
}

/// Keep the toolbar inside the monitor it is drawn on.
pub fn monitor_for(monitors: &[Monitor], x: i32, y: i32) -> RectI {
    monitors
        .iter()
        .find(|m| m.rect.contains(x, y))
        .map(|m| m.rect)
        .unwrap_or(RectI {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        })
}
