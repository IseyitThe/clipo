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
    /// Points in virtual-desktop pixels, so moving or resizing the area keeps
    /// the drawing where it was put.
    pub points: Vec<(i32, i32)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    fn west(self) -> bool {
        matches!(self, Handle::W | Handle::NW | Handle::SW)
    }
    fn east(self) -> bool {
        matches!(self, Handle::E | Handle::NE | Handle::SE)
    }
    fn north(self) -> bool {
        matches!(self, Handle::N | Handle::NE | Handle::NW)
    }
    fn south(self) -> bool {
        matches!(self, Handle::S | Handle::SE | Handle::SW)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grab {
    Resize(Handle),
    Move,
}

pub struct Editor {
    /// The whole desktop as captured, so any crop rectangle is a row copy.
    desktop: Frame,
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
    /// Whether the folded toolbar is open while the pointer is on it.
    pub expanded: bool,
    /// The whole virtual desktop: the area can never leave it.
    bounds: RectI,
    pub grab: Option<Grab>,
    grab_rect: RectI,
    grab_start: (i32, i32),
    /// True while Space is held: dragging inside moves the area.
    pub space: bool,
}

fn desktop_bounds(monitors: &[Monitor], fallback: RectI) -> RectI {
    let mut bounds = fallback;
    for m in monitors {
        let x = bounds.x.min(m.rect.x);
        let y = bounds.y.min(m.rect.y);
        let right = bounds.right().max(m.rect.right());
        let bottom = bounds.bottom().max(m.rect.bottom());
        bounds = RectI {
            x,
            y,
            w: right - x,
            h: bottom - y,
        };
    }
    bounds
}

impl Editor {
    pub fn new(rect: RectI, monitors: &[Monitor], frames: &[Frame]) -> Option<Self> {
        let bounds = desktop_bounds(monitors, rect);
        // One copy of the whole desktop, plus a canvas that is never resized:
        // moving or resizing the crop then costs a row copy, not a new bitmap.
        let desktop = capture::stitch(&bounds, monitors, frames)?;
        let canvas = Surface::blank(bounds.w, bounds.h)?;
        let scale = monitors
            .iter()
            .find(|m| m.rect.contains(rect.x, rect.y))
            .map(|m| (m.dpi as f32 / 96.0).clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let mut editor = Self {
            desktop,
            canvas,
            origin: (rect.x, rect.y),
            size: (rect.w, rect.h),
            shapes: Vec::new(),
            tool: Tool::Pen,
            color: DEFAULT_COLOR,
            current: None,
            scale,
            expanded: false,
            bounds,
            grab: None,
            grab_rect: rect,
            grab_start: (0, 0),
            space: false,
        };
        editor.restore();
        Some(editor)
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

    /// How close to the border the pointer counts as a resize handle.
    pub fn band(&self) -> i32 {
        (7.0 * self.scale).round().max(5.0) as i32
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.origin.0
            && y >= self.origin.1
            && x < self.origin.0 + self.size.0
            && y < self.origin.1 + self.size.1
    }

    /// Inside the area or on its border, where Space-drag can pick it up.
    pub fn inside_or_near(&self, x: i32, y: i32) -> bool {
        let b = self.band();
        x >= self.origin.0 - b
            && y >= self.origin.1 - b
            && x <= self.origin.0 + self.size.0 + b
            && y <= self.origin.1 + self.size.1 + b
    }

    /// Which resize handle the pointer is on, if any.
    pub fn resize_hit(&self, x: i32, y: i32) -> Option<Handle> {
        if !self.inside_or_near(x, y) {
            return None;
        }
        let r = self.rect();
        let b = self.band();
        let near_l = (x - r.x).abs() <= b;
        let near_r = (x - r.right()).abs() <= b;
        let near_t = (y - r.y).abs() <= b;
        let near_b = (y - r.bottom()).abs() <= b;
        match (near_l, near_r, near_t, near_b) {
            (true, _, true, _) => Some(Handle::NW),
            (_, true, true, _) => Some(Handle::NE),
            (true, _, _, true) => Some(Handle::SW),
            (_, true, _, true) => Some(Handle::SE),
            (true, _, _, _) => Some(Handle::W),
            (_, true, _, _) => Some(Handle::E),
            (_, _, true, _) => Some(Handle::N),
            (_, _, _, true) => Some(Handle::S),
            _ => None,
        }
    }

    pub fn start_resize(&mut self, handle: Handle, x: i32, y: i32) {
        self.grab = Some(Grab::Resize(handle));
        self.grab_rect = self.rect();
        self.grab_start = (x, y);
    }

    pub fn start_move(&mut self, x: i32, y: i32) {
        self.grab = Some(Grab::Move);
        self.grab_rect = self.rect();
        self.grab_start = (x, y);
    }

    pub fn end_grab(&mut self) {
        self.grab = None;
    }

    /// Follow the pointer while moving or resizing, then rebuild the canvas.
    pub fn update_grab(&mut self, x: i32, y: i32) -> bool {
        let Some(grab) = self.grab else {
            return false;
        };
        let dx = x - self.grab_start.0;
        let dy = y - self.grab_start.1;
        let mut r = self.grab_rect;

        match grab {
            Grab::Move => {
                r.x = (r.x + dx).clamp(self.bounds.x, (self.bounds.right() - r.w).max(self.bounds.x));
                r.y = (r.y + dy).clamp(self.bounds.y, (self.bounds.bottom() - r.h).max(self.bounds.y));
            }
            Grab::Resize(handle) => {
                let min = (24.0 * self.scale).round() as i32;
                if handle.west() {
                    let nx = (r.x + dx).clamp(self.bounds.x, r.right() - min);
                    r.w = r.right() - nx;
                    r.x = nx;
                }
                if handle.east() {
                    let nr = (r.right() + dx)
                        .min(self.bounds.right())
                        .max(r.x + min);
                    r.w = nr - r.x;
                }
                if handle.north() {
                    let ny = (r.y + dy).clamp(self.bounds.y, r.bottom() - min);
                    r.h = r.bottom() - ny;
                    r.y = ny;
                }
                if handle.south() {
                    let nb = (r.bottom() + dy)
                        .min(self.bounds.bottom())
                        .max(r.y + min);
                    r.h = nb - r.y;
                }
            }
        }

        if r == self.rect() {
            return false;
        }
        self.rebuild(r)
    }

    /// Set the area to a new rectangle and restore the canvas from the desktop
    /// copy, then draw every shape again at its place on the screen.
    pub fn rebuild(&mut self, rect: RectI) -> bool {
        if rect.w < 1 || rect.h < 1 {
            return false;
        }
        self.origin = (rect.x, rect.y);
        self.size = (rect.w, rect.h);
        self.restore();
        true
    }

    /// Start a shape at a virtual-desktop point.
    pub fn begin(&mut self, x: i32, y: i32) {
        let point = self.clamp_point(x, y);
        self.current = Some(Shape {
            tool: self.tool,
            color: self.color,
            points: vec![point],
        });
    }

    /// Extend the shape being dragged.
    pub fn drag(&mut self, x: i32, y: i32) {
        let point = self.clamp_point(x, y);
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

    fn clamp_point(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x.clamp(self.origin.0, self.origin.0 + self.size.0),
            y.clamp(self.origin.1, self.origin.1 + self.size.1),
        )
    }

    /// The same shape in canvas pixels, for drawing.
    fn local_shape(&self, shape: &Shape) -> Shape {
        Shape {
            tool: shape.tool,
            color: shape.color,
            points: shape
                .points
                .iter()
                .map(|(x, y)| (x - self.origin.0, y - self.origin.1))
                .collect(),
        }
    }

    fn redraw(&self) {
        let width = self.stroke_width();
        for shape in &self.shapes {
            draw_shape(&self.canvas, &self.local_shape(shape), width);
        }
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
        draw_shape(&self.canvas, &self.local_shape(&shape), self.stroke_width());
        self.shapes.push(shape);
    }

    /// Forget the newest shape and repaint from the captured pixels.
    pub fn undo(&mut self) {
        if self.shapes.pop().is_none() {
            return;
        }
        self.restore();
    }

    /// Copy the current area out of the desktop frame and redraw every shape.
    fn restore(&mut self) {
        if self.canvas.bgra.is_null() {
            return;
        }
        let (w, h) = (self.size.0.max(0) as usize, self.size.1.max(0) as usize);
        let ox = self.origin.0 - self.bounds.x;
        let oy = self.origin.1 - self.bounds.y;
        let src_stride = self.desktop.stride();
        let dst_stride = self.bounds.w as usize * 4;
        let src_w = self.desktop.width as i32;
        let src_h = self.desktop.height as i32;
        for row in 0..h {
            let sy = oy + row as i32;
            if sy < 0 || sy >= src_h {
                continue;
            }
            let x0 = ox.max(0);
            let x1 = (ox + w as i32).min(src_w);
            if x1 <= x0 {
                continue;
            }
            let count = (x1 - x0) as usize * 4;
            let dst_x = (x0 - ox) as usize * 4;
            let src_start = sy as usize * src_stride + x0 as usize * 4;
            let dst_start = row * dst_stride + dst_x;
            if src_start + count <= self.desktop.bgra.len()
                && dst_start + count <= (dst_stride * self.bounds.h as usize)
            {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.desktop.bgra.as_ptr().add(src_start),
                        self.canvas.bgra.add(dst_start),
                        count,
                    );
                }
            }
        }
        self.redraw();
    }

    /// The annotated area, ready to copy and save.
    pub fn to_frame(&self) -> Frame {
        let (w, h) = (self.size.0.max(0) as usize, self.size.1.max(0) as usize);
        let stride = self.bounds.w as usize * 4;
        let mut bgra = vec![0u8; w * h * 4];
        if !self.canvas.bgra.is_null() {
            for row in 0..h {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.canvas.bgra.add(row * stride),
                        bgra.as_mut_ptr().add(row * w * 4),
                        w * 4,
                    );
                }
            }
        }
        // GDI leaves alpha at zero; a screenshot is opaque.
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Frame {
            width: w as u32,
            height: h as u32,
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
    /// The selection leaves no room above or below, so the toolbar has to sit
    /// on the image: it starts as a small handle and opens when hovered.
    pub collapsed: bool,
    pub handle: RECT,
}


pub fn layout(selection: RectI, scale: f32, monitor: RectI) -> Layout {
    let px = |v: f32| (v * scale).round() as i32;
    let button = px(28.0);
    let gap = px(4.0);
    let pad = px(7.0);
    let dot = px(16.0);
    let dot_gap = px(7.0);
    let section = px(10.0);
    let margin = px(8.0);
    let spacing = px(10.0);

    // Horizontal bar: tools, colours, confirm in one row.
    let h_width = pad * 2 + button * 4 + gap * 2 + section * 2 + dot * 5 + dot_gap * 4;
    let h_height = pad * 2 + button;
    // Vertical bar: one column, used beside the selection.
    let v_width = pad * 2 + button;
    let v_height = pad * 2 + button * 4 + gap * 2 + section * 2 + dot * 5 + dot_gap * 4;

    let centered_left = |width: i32| {
        (selection.x + (selection.w - width) / 2).clamp(
            monitor.x + px(4.0),
            (monitor.right() - width - px(4.0)).max(monitor.x),
        )
    };
    let centered_top = |height: i32| {
        (selection.y + (selection.h - height) / 2).clamp(
            monitor.y + px(4.0),
            (monitor.y + monitor.h - height - px(4.0)).max(monitor.y),
        )
    };

    // Prefer the space outside the selection: above it, then below it (row),
    // then either side (column). Only when nothing fits does the toolbar have
    // to overlap the image, and then it stays folded into a handle.
    let above = selection.y - h_height - spacing;
    let below = selection.y + selection.h + spacing;
    let left_side = selection.x - v_width - spacing;
    let right_side = selection.x + selection.w + spacing;

    let collapsed;
    let vertical;
    let (left, top, width, height);
    if above >= monitor.y + px(4.0) {
        width = h_width;
        height = h_height;
        vertical = false;
        collapsed = false;
        left = centered_left(width);
        top = above;
    } else if below + h_height <= monitor.y + monitor.h - px(4.0) {
        width = h_width;
        height = h_height;
        vertical = false;
        collapsed = false;
        left = centered_left(width);
        top = below;
    } else if left_side >= monitor.x + px(4.0) {
        width = v_width;
        height = v_height;
        vertical = true;
        collapsed = false;
        left = left_side;
        top = centered_top(height);
    } else if right_side + v_width <= monitor.x + monitor.w - px(4.0) {
        width = v_width;
        height = v_height;
        vertical = true;
        collapsed = false;
        left = right_side;
        top = centered_top(height);
    } else {
        width = h_width;
        height = h_height;
        vertical = false;
        collapsed = true;
        left = centered_left(width);
        top = selection.y + px(8.0);
    }

    let bar = RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };

    // The handle sits in the top-right corner of the selection, out of the
    // way of the image's start.
    let handle = RECT {
        left: selection.x + selection.w - margin - button,
        top: selection.y + margin,
        right: selection.x + selection.w - margin,
        bottom: selection.y + margin + button,
    };

    let mut tools = [(Tool::Pen, RECT::default()); 3];
    let mut colors = [RECT::default(); 5];
    let confirm;

    if vertical {
        let mut y = top + pad;
        for (slot, tool) in tools.iter_mut().zip([Tool::Pen, Tool::Arrow, Tool::Rect]) {
            *slot = (
                tool,
                RECT {
                    left: left + pad,
                    top: y,
                    right: left + pad + button,
                    bottom: y + button,
                },
            );
            y += button + gap;
        }

        y += section - gap;
        let dot_left = left + pad + (button - dot) / 2;
        for rect in colors.iter_mut() {
            *rect = RECT {
                left: dot_left,
                top: y,
                right: dot_left + dot,
                bottom: y + dot,
            };
            y += dot + dot_gap;
        }

        y += section - dot_gap;
        confirm = RECT {
            left: left + pad,
            top: y,
            right: left + pad + button,
            bottom: y + button,
        };
    } else {
        let row = top + pad;
        let mut x = left + pad;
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
        for rect in colors.iter_mut() {
            *rect = RECT {
                left: x,
                top: dot_top,
                right: x + dot,
                bottom: dot_top + dot,
            };
            x += dot + dot_gap;
        }

        x += section - dot_gap;
        confirm = RECT {
            left: x,
            top: row,
            right: x + button,
            bottom: row + button,
        };
    }

    Layout {
        bar,
        tools,
        colors,
        confirm,
        collapsed,
        handle,
    }
}

pub enum ToolbarHit {
    Tool(Tool),
    Color(u32),
    Confirm,
    /// Open the folded toolbar.
    Expand,
}

pub fn hit_test(layout: &Layout, expanded: bool, x: i32, y: i32) -> Option<ToolbarHit> {
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if layout.collapsed && !expanded {
        return if inside(&layout.handle) {
            Some(ToolbarHit::Expand)
        } else {
            None
        };
    }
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

/// True while the pointer is on the toolbar as it is drawn right now.
pub fn pointer_over(layout: &Layout, expanded: bool, x: i32, y: i32) -> bool {
    let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    if layout.collapsed && !expanded {
        inside(&layout.handle)
    } else {
        inside(&layout.bar)
    }
}

/// Paint the toolbar into an overlay's back buffer.
pub fn draw_toolbar(
    surface: &Surface,
    dc: HDC,
    layout: &Layout,
    expanded: bool,
    tool: Tool,
    color: u32,
    icon: &gdi::Text,
) {
    const BAR: u32 = 0x00_1A_1A_1F;
    const EDGE: u32 = 0x00_3A_3A44;
    const ACTIVE: u32 = 0x00_32_323A;
    const ICON: u32 = 0x00_F2_F2F5;
    const ICON_DIM: u32 = 0x00_A8_A8_B2;

    let name = |tool: Tool| match tool {
        Tool::Pen => "pencil",
        Tool::Arrow => "arrow-up-right",
        Tool::Rect => "square",
    };

    if layout.collapsed && !expanded {
        // Folded: one round button carrying the current tool.
        let handle = layout.handle;
        let radius = (handle.right - handle.left) as f32 / 2.0;
        let rim = RECT {
            left: handle.left - 1,
            top: handle.top - 1,
            right: handle.right + 1,
            bottom: handle.bottom + 1,
        };
        surface.fill_round_aa(rim, EDGE, radius + 1.0);
        surface.fill_round_aa(handle, BAR, radius);
        if let Some(glyph) = crate::icons::glyph(name(tool)) {
            let text = glyph.to_string();
            let (w, h) = icon.measure(dc, &text);
            let x = handle.left + ((handle.right - handle.left) - w) / 2;
            let y = handle.top + ((handle.bottom - handle.top) - h) / 2;
            icon.draw(
                dc,
                &text,
                RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                ICON,
                false,
            );
        }
        return;
    }

    surface.fill_round_aa(layout.bar, BAR, 12.0);
    gdi::frame_rect(dc, layout.bar, EDGE, 1);

    for (slot, rect) in &layout.tools {
        let active = *slot == tool;
        if active {
            surface.fill_round_aa(*rect, ACTIVE, 8.0);
        }
        if let Some(glyph) = crate::icons::glyph(name(*slot)) {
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