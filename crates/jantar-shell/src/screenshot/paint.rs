//! Drawing the screenshot's mark-up: shapes kept in layout coordinates, drawn onto any
//! pixmap through a [`View`] (a monitor's overlay at its own scale, or the saved picture at
//! the export scale), so what is on screen is what is saved. Also the redaction (pixelate,
//! blur) and the toolbar's icons.

use jantar_config::Color;
use jantar_ui::{Rect as UiRect, Style, Text};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Layout coordinates -> pixmap pixels: `(x - ox) * k`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub ox: f32,
    pub oy: f32,
    pub k: f32,
}

impl View {
    pub fn pt(self, p: (f32, f32)) -> (f32, f32) {
        ((p.0 - self.ox) * self.k, (p.1 - self.oy) * self.k)
    }
}

/// A drawing tool. `Selection` adjusts the area instead of drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Selection,
    Pencil,
    Line,
    Arrow,
    Rectangle,
    Box,
    Circle,
    Marker,
    Text,
    Counter,
    Pixelate,
    Blur,
}

impl Tool {
    /// The tools in toolbar order.
    pub const ALL: [Tool; 12] = [
        Tool::Selection,
        Tool::Pencil,
        Tool::Line,
        Tool::Arrow,
        Tool::Rectangle,
        Tool::Box,
        Tool::Circle,
        Tool::Marker,
        Tool::Text,
        Tool::Counter,
        Tool::Pixelate,
        Tool::Blur,
    ];

    /// The key that picks it (as Flameshot has them; Box and Blur are ours).
    pub fn key(self) -> char {
        match self {
            Tool::Selection => 's',
            Tool::Pencil => 'p',
            Tool::Line => 'd',
            Tool::Arrow => 'a',
            Tool::Rectangle => 'r',
            Tool::Box => 'x',
            Tool::Circle => 'c',
            Tool::Marker => 'm',
            Tool::Text => 't',
            Tool::Counter => 'n',
            Tool::Pixelate => 'b',
            Tool::Blur => 'u',
        }
    }

    pub fn from_key(c: char) -> Option<Tool> {
        Self::ALL.into_iter().find(|t| t.key() == c)
    }
}

/// A shape of the mark-up, in layout coordinates. `width` is in logical px.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Pencil {
        points: Vec<(f32, f32)>,
        color: Color,
        width: f32,
    },
    Marker {
        points: Vec<(f32, f32)>,
        color: Color,
        width: f32,
    },
    Line {
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
        width: f32,
    },
    Arrow {
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
        width: f32,
    },
    Rectangle {
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
        width: f32,
    },
    Box {
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
    },
    Circle {
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
        width: f32,
    },
    Text {
        at: (f32, f32),
        text: String,
        color: Color,
        size: f32,
    },
    Counter {
        at: (f32, f32),
        n: u32,
        color: Color,
        size: f32,
    },
    /// Average colors in blocks of `block` logical px, each shifted a little at random.
    Pixelate {
        a: (f32, f32),
        b: (f32, f32),
        block: f32,
        seed: u64,
    },
    /// Blocks of `block` logical px, with noise, then blurred over the block size.
    Blur {
        a: (f32, f32),
        b: (f32, f32),
        block: f32,
        seed: u64,
    },
}

impl Shape {
    /// A two-point shape from `tool`, or None for the other tools.
    pub fn two_point(
        tool: Tool,
        a: (f32, f32),
        b: (f32, f32),
        color: Color,
        width: f32,
        seed: u64,
    ) -> Option<Shape> {
        Some(match tool {
            Tool::Line => Shape::Line { a, b, color, width },
            Tool::Arrow => Shape::Arrow { a, b, color, width },
            Tool::Rectangle => Shape::Rectangle { a, b, color, width },
            Tool::Box => Shape::Box { a, b, color },
            Tool::Circle => Shape::Circle { a, b, color, width },
            Tool::Pixelate => Shape::Pixelate {
                a,
                b,
                block: pixel_block(width),
                seed,
            },
            Tool::Blur => Shape::Blur {
                a,
                b,
                block: blur_block(width),
                seed,
            },
            _ => return None,
        })
    }

    /// Too small to keep (a click with a two-point tool).
    pub fn is_tiny(&self) -> bool {
        let far = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) >= 2.0;
        match self {
            Shape::Pencil { points, .. } | Shape::Marker { points, .. } => points.is_empty(),
            Shape::Line { a, b, .. }
            | Shape::Arrow { a, b, .. }
            | Shape::Rectangle { a, b, .. }
            | Shape::Box { a, b, .. }
            | Shape::Circle { a, b, .. }
            | Shape::Pixelate { a, b, .. }
            | Shape::Blur { a, b, .. } => !far(*a, *b),
            Shape::Text { text, .. } => text.trim().is_empty(),
            Shape::Counter { .. } => false,
        }
    }
}

/// The pixelate block for a thickness: never under 10 logical px.
pub fn pixel_block(width: f32) -> f32 {
    (width * 3.0).max(10.0)
}

/// The blur's block: larger, so that letters of usual sizes are gone.
pub fn blur_block(width: f32) -> f32 {
    (width * 3.0).max(12.0)
}

/// Make a line 0°, 45° or 90° from `a` (Ctrl while drawing).
pub fn straighten(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let ang = dy.atan2(dx);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (ang / step).round() * step;
    let len = (dx * dx + dy * dy).sqrt();
    (a.0 + len * snapped.cos(), a.1 + len * snapped.sin())
}

/// Make a rectangle square, or an ellipse a circle (Ctrl while drawing).
pub fn square(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let s = dx.abs().max(dy.abs());
    (a.0 + s * dx.signum(), a.1 + s * dy.signum())
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width: width.max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn rect_of(v: View, a: (f32, f32), b: (f32, f32)) -> Option<tiny_skia::Rect> {
    let (a, b) = (v.pt(a), v.pt(b));
    tiny_skia::Rect::from_ltrb(a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

fn polyline(v: View, points: &[(f32, f32)]) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let first = v.pt(*points.first()?);
    pb.move_to(first.0, first.1);
    if points.len() == 1 {
        // A dot.
        pb.line_to(first.0 + 0.01, first.1);
    }
    for p in &points[1..] {
        let p = v.pt(*p);
        pb.line_to(p.0, p.1);
    }
    pb.finish()
}

/// Draw `shapes` onto `pm` (in order: a redaction also covers the shapes under it).
pub fn draw(pm: &mut Pixmap, shapes: &[Shape], v: View, text: &mut Text, font: &str) {
    for s in shapes {
        draw_one(pm, s, v, text, font);
    }
}

/// Draw one shape; text and numbers need the fonts in `text`.
pub fn draw_one(pm: &mut Pixmap, shape: &Shape, v: View, text: &mut Text, font: &str) {
    draw_at(pm, shape, v, text, font, (0, 0));
}

/// [`draw_one`] onto a piece of the canvas whose top left corner is the canvas's pixel
/// `off`: every position is worked out on the whole canvas and only then moved by whole
/// pixels, so the piece has exactly the pixels the canvas would.
fn draw_at(pm: &mut Pixmap, shape: &Shape, v: View, text: &mut Text, font: &str, off: (i32, i32)) {
    let clip = UiRect {
        x: 0,
        y: 0,
        w: pm.width(),
        h: pm.height(),
    };
    match shape {
        Shape::Text {
            at,
            text: s,
            color,
            size,
        } => {
            let st = Style {
                font,
                px: size * v.k,
                color: *color,
            };
            let p = v.pt(*at);
            let lh = jantar_ui::line_height(st.px) as i32;
            for (i, line) in s.split('\n').enumerate() {
                let (x, y) = (p.0 as i32, p.1 as i32 + i as i32 * lh);
                text.draw(pm, line, &st, x - off.0, y - off.1, clip);
            }
        }
        Shape::Counter { at, n, color, size } => {
            let r = size * v.k;
            let c = v.pt(*at);
            if let Some(path) = PathBuilder::from_circle(c.0, c.1, r) {
                pm.fill_path(
                    &path,
                    &paint(*color),
                    FillRule::Winding,
                    Transform::from_translate(-off.0 as f32, -off.1 as f32),
                    None,
                );
            }
            let st = counter_style(*color, r, font);
            let label = n.to_string();
            let (tw, th) = text.measure(&label, &st);
            let (x, y) = ((c.0 - tw as f32 / 2.0) as i32, (c.1 - th as f32 / 2.0) as i32);
            text.draw(pm, &label, &st, x - off.0, y - off.1, clip);
        }
        // Only text and numbers are drawn onto pieces (`off` is then (0, 0) here).
        _ => draw_plain(pm, shape, v),
    }
}

/// The number's style on a counter of radius `r` px.
fn counter_style(color: Color, r: f32, font: &str) -> Style<'_> {
    let fg = if luma(color) > 150 {
        Color::rgb(0, 0, 0)
    } else {
        Color::rgb(255, 255, 255)
    };
    Style {
        font,
        px: r * 1.15,
        color: fg,
    }
}

/// A text or a number drawn into a small picture of its own, cut to a `canvas` (the
/// picture it goes on): its place on the canvas (px) and its pixels. The fonts are the
/// main thread's, so the saved picture gets its text this way and is composed elsewhere.
pub fn sprite(
    shape: &Shape,
    v: View,
    text: &mut Text,
    font: &str,
    canvas: (u32, u32),
) -> Option<(i32, i32, Pixmap)> {
    // Its extent on the canvas (px).
    let (l, t, r, b) = match shape {
        Shape::Text {
            at,
            text: s,
            color,
            size,
        } => {
            let st = Style {
                font,
                px: size * v.k,
                color: *color,
            };
            let lh = jantar_ui::line_height(st.px) as f32;
            let lines: Vec<&str> = s.split('\n').collect();
            let w = lines.iter().map(|l| text.measure(l, &st).0).max().unwrap_or(0) as f32;
            let p = v.pt(*at);
            (p.0, p.1, p.0 + w, p.1 + lh * lines.len() as f32)
        }
        Shape::Counter { at, n, color, size } => {
            let r = size * v.k;
            let c = v.pt(*at);
            let (tw, th) = text.measure(&n.to_string(), &counter_style(*color, r, font));
            let (hw, hh) = (r.max(tw as f32 / 2.0), r.max(th as f32 / 2.0));
            (c.0 - hw, c.1 - hh, c.0 + hw, c.1 + hh)
        }
        _ => return None,
    };
    // Room for glyphs reaching past their advance, and for the antialiasing.
    let pad = (4.0 * v.k).ceil() as i32 + 2;
    let x0 = (l.floor() as i32 - pad).max(0);
    let y0 = (t.floor() as i32 - pad).max(0);
    let x1 = (r.ceil() as i32 + pad).min(canvas.0 as i32);
    let y1 = (b.ceil() as i32 + pad).min(canvas.1 as i32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut pm = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)?;
    draw_at(&mut pm, shape, v, text, font, (x0, y0));
    Some((x0, y0, pm))
}

/// Draw a shape that needs no fonts (text and numbers are left out): any thread.
pub fn draw_plain(pm: &mut Pixmap, shape: &Shape, v: View) {
    let id = Transform::identity();
    match shape {
        Shape::Pencil { points, color, width } => {
            if let Some(path) = polyline(v, points) {
                pm.stroke_path(&path, &paint(*color), &stroke(width * v.k), id, None);
            }
        }
        Shape::Marker { points, color, width } => {
            if let Some(path) = polyline(v, points) {
                let mut c = *color;
                c.a = 110;
                // Square ends, like a highlighter's tip; three times as wide as a pencil.
                let mut st = stroke(width * 3.0 * v.k);
                st.line_cap = LineCap::Square;
                // Drawn as one shape so overlapping parts are not darker, on a layer as
                // big as the stroke (square caps reach out half the width, diagonally more).
                let b = path.bounds();
                let pad = st.width + 2.0;
                let x0 = (b.left() - pad).floor().max(0.0) as i32;
                let y0 = (b.top() - pad).floor().max(0.0) as i32;
                let x1 = ((b.right() + pad).ceil() as i32).min(pm.width() as i32);
                let y1 = ((b.bottom() + pad).ceil() as i32).min(pm.height() as i32);
                if x1 > x0
                    && y1 > y0
                    && let Some(mut layer) = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)
                {
                    let mut p = paint(c);
                    p.set_color_rgba8(c.r, c.g, c.b, 255);
                    let shift = Transform::from_translate(-x0 as f32, -y0 as f32);
                    layer.stroke_path(&path, &p, &st, shift, None);
                    let pp = tiny_skia::PixmapPaint {
                        opacity: f32::from(c.a) / 255.0,
                        ..Default::default()
                    };
                    pm.draw_pixmap(x0, y0, layer.as_ref(), &pp, id, None);
                }
            }
        }
        Shape::Line { a, b, color, width } => {
            if let Some(path) = polyline(v, &[*a, *b]) {
                pm.stroke_path(&path, &paint(*color), &stroke(width * v.k), id, None);
            }
        }
        Shape::Arrow { a, b, color, width } => arrow(pm, v, *a, *b, *color, *width),
        Shape::Rectangle { a, b, color, width } => {
            if let Some(r) = rect_of(v, *a, *b) {
                let path = PathBuilder::from_rect(r);
                let mut st = stroke(width * v.k);
                st.line_join = LineJoin::Miter;
                pm.stroke_path(&path, &paint(*color), &st, id, None);
            }
        }
        Shape::Box { a, b, color } => {
            if let Some(r) = rect_of(v, *a, *b) {
                let mut p = paint(*color);
                p.set_color_rgba8(color.r, color.g, color.b, 255);
                pm.fill_rect(r, &p, id, None);
            }
        }
        Shape::Circle { a, b, color, width } => {
            if let Some(path) = rect_of(v, *a, *b).and_then(PathBuilder::from_oval) {
                pm.stroke_path(&path, &paint(*color), &stroke(width * v.k), id, None);
            }
        }
        Shape::Text { .. } | Shape::Counter { .. } => {}
        Shape::Pixelate { a, b, block, seed } => {
            if let Some(r) = rect_of(v, *a, *b) {
                pixelate(pm, r, v, *block, Some(*seed));
            }
        }
        Shape::Blur { a, b, block, seed } => {
            if let Some(r) = rect_of(v, *a, *b) {
                pixelate(pm, r, v, *block, Some(*seed));
                let radius = (block * v.k * 0.75).round().max(1.0) as usize;
                blur_rect(pm, r, radius);
            }
        }
    }
}

fn luma(c: Color) -> u32 {
    (u32::from(c.r) * 299 + u32::from(c.g) * 587 + u32::from(c.b) * 114) / 1000
}

fn arrow(pm: &mut Pixmap, v: View, a: (f32, f32), b: (f32, f32), color: Color, width: f32) {
    let (pa, pb) = (v.pt(a), v.pt(b));
    let (dx, dy) = (pb.0 - pa.0, pb.1 - pa.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.5 {
        return;
    }
    let w = width * v.k;
    let (ux, uy) = (dx / len, dy / len);
    let head = (w * 4.0 + 6.0 * v.k).min(len);
    let half = head * 0.55;
    let base = (pb.0 - ux * head, pb.1 - uy * head);
    let id = Transform::identity();
    let mut shaft = PathBuilder::new();
    shaft.move_to(pa.0, pa.1);
    // The shaft ends inside the head so its round cap does not show at the tip.
    shaft.line_to(base.0 + ux * head * 0.3, base.1 + uy * head * 0.3);
    if let Some(path) = shaft.finish() {
        pm.stroke_path(&path, &paint(color), &stroke(w), id, None);
    }
    let mut tip = PathBuilder::new();
    tip.move_to(pb.0, pb.1);
    tip.line_to(base.0 - uy * half, base.1 + ux * half);
    tip.line_to(base.0 + uy * half, base.1 - ux * half);
    tip.close();
    if let Some(path) = tip.finish() {
        pm.fill_path(&path, &paint(color), FillRule::Winding, id, None);
    }
}

/// Pixel bounds of `r` inside `pm`: (x0, y0, x1, y1).
fn pixel_bounds(pm: &Pixmap, r: tiny_skia::Rect) -> Option<(usize, usize, usize, usize)> {
    let x0 = r.left().floor().max(0.0) as usize;
    let y0 = r.top().floor().max(0.0) as usize;
    let x1 = (r.right().ceil() as usize).min(pm.width() as usize);
    let y1 = (r.bottom().ceil() as usize).min(pm.height() as usize);
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

/// Replace the pixels of `r` by the average of their block. Blocks are `block` logical px
/// on a grid fixed in the layout, so they line up across monitors and with the saved
/// picture. With `noise`, each block's color is also shifted a little at random: a
/// blurred word can then not be found again by trying fonts and texts until the blocks
/// match.
pub fn pixelate(pm: &mut Pixmap, r: tiny_skia::Rect, v: View, block: f32, noise: Option<u64>) {
    let Some((x0, y0, x1, y1)) = pixel_bounds(pm, r) else {
        return;
    };
    // The block grid in pixmap px: a block edge at layout x = n * block.
    let grid = |px: usize, o: f32| -> i64 {
        let layout = px as f32 / v.k + o;
        (layout / block).floor() as i64
    };
    let w = pm.width() as usize;
    let data = pm.data_mut();
    let mut y = y0;
    while y < y1 {
        let gy = grid(y, v.oy);
        // The rows of this block row.
        let mut ye = y + 1;
        while ye < y1 && grid(ye, v.oy) == gy {
            ye += 1;
        }
        let mut x = x0;
        while x < x1 {
            let gx = grid(x, v.ox);
            let mut xe = x + 1;
            while xe < x1 && grid(xe, v.ox) == gx {
                xe += 1;
            }
            let mut sum = [0u64; 4];
            for yy in y..ye {
                for xx in x..xe {
                    let o = (yy * w + xx) * 4;
                    for c in 0..4 {
                        sum[c] += u64::from(data[o + c]);
                    }
                }
            }
            let n = ((ye - y) * (xe - x)) as u64;
            let mut avg = [0u8; 4];
            for c in 0..4 {
                avg[c] = ((sum[c] + n / 2) / n) as u8;
            }
            if let Some(seed) = noise {
                let h = hash(seed, gx, gy);
                for c in 0..3 {
                    // ±24 per channel, kept premultiplied (not above alpha).
                    let d = ((h >> (c * 8)) & 0xff) as i32 * 48 / 255 - 24;
                    avg[c] = (i32::from(avg[c]) + d).clamp(0, i32::from(avg[3])) as u8;
                }
            }
            for yy in y..ye {
                for xx in x..xe {
                    let o = (yy * w + xx) * 4;
                    data[o..o + 4].copy_from_slice(&avg);
                }
            }
            x = xe;
        }
        y = ye;
    }
}

fn hash(seed: u64, x: i64, y: i64) -> u64 {
    // splitmix64 over the block's place.
    let mut z = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Blur the pixels of `r` (only them: the edge stays sharp, as a redaction should).
pub fn blur_rect(pm: &mut Pixmap, r: tiny_skia::Rect, radius: usize) {
    let Some((x0, y0, x1, y1)) = pixel_bounds(pm, r) else {
        return;
    };
    let (w, h) = (x1 - x0, y1 - y0);
    let stride = pm.width() as usize * 4;
    let mut buf = Vec::with_capacity(w * h * 4);
    {
        let data = pm.data();
        for y in y0..y1 {
            buf.extend_from_slice(&data[y * stride + x0 * 4..y * stride + x1 * 4]);
        }
    }
    crate::render::box_blur(&mut buf, w, h, radius.min(w.max(h)));
    let data = pm.data_mut();
    for (i, y) in (y0..y1).enumerate() {
        data[y * stride + x0 * 4..y * stride + x1 * 4].copy_from_slice(&buf[i * w * 4..(i + 1) * w * 4]);
    }
}

/// A button's icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Tool(Tool),
    Undo,
    Redo,
    Color,
    Copy,
    Save,
    Close,
}

/// Draw `icon` in white, centered at `c`, `s` px big.
pub fn icon(pm: &mut Pixmap, icon: Icon, c: (f32, f32), s: f32, color: Color, swatch: Color) {
    let id = Transform::identity();
    let p = paint(color);
    let st = |w: f32| stroke(w * s / 20.0);
    // Coordinates on a 20×20 grid around c.
    let at = |x: f32, y: f32| (c.0 + (x - 10.0) * s / 20.0, c.1 + (y - 10.0) * s / 20.0);
    let line = |pm: &mut Pixmap, pts: &[(f32, f32)], w: f32| {
        let mut pb = PathBuilder::new();
        let f = at(pts[0].0, pts[0].1);
        pb.move_to(f.0, f.1);
        for q in &pts[1..] {
            let q = at(q.0, q.1);
            pb.line_to(q.0, q.1);
        }
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &p, &st(w), id, None);
        }
    };
    let fill = |pm: &mut Pixmap, pts: &[(f32, f32)]| {
        let mut pb = PathBuilder::new();
        let f = at(pts[0].0, pts[0].1);
        pb.move_to(f.0, f.1);
        for q in &pts[1..] {
            let q = at(q.0, q.1);
            pb.line_to(q.0, q.1);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            pm.fill_path(&path, &p, FillRule::Winding, id, None);
        }
    };
    let rect = |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, filled: bool, lw: f32| {
        let (a, b) = (at(x, y), at(x + w, y + h));
        if let Some(r) = tiny_skia::Rect::from_ltrb(a.0, a.1, b.0, b.1) {
            if filled {
                pm.fill_rect(r, &p, id, None);
            } else {
                pm.stroke_path(&PathBuilder::from_rect(r), &p, &st(lw), id, None);
            }
        }
    };
    match icon {
        Icon::Tool(Tool::Selection) => {
            // A dashed frame with a cursor.
            for (a, b) in [
                ((3.0, 3.0), (7.0, 3.0)),
                ((10.0, 3.0), (14.0, 3.0)),
                ((3.0, 3.0), (3.0, 7.0)),
                ((3.0, 10.0), (3.0, 14.0)),
                ((17.0, 3.0), (17.0, 7.0)),
                ((3.0, 17.0), (7.0, 17.0)),
            ] {
                line(pm, &[a, b], 1.6);
            }
            fill(pm, &[(9.0, 9.0), (18.0, 13.0), (14.0, 14.0), (13.0, 18.0)]);
        }
        Icon::Tool(Tool::Pencil) => {
            // A pencil on the diagonal: the tip, the body, a gap, the eraser.
            fill(pm, &[(3.0, 17.0), (7.2, 15.5), (4.5, 12.8)]);
            fill(pm, &[(7.85, 14.83), (15.0, 7.68), (12.32, 5.0), (5.17, 12.15)]);
            fill(pm, &[(15.65, 7.03), (17.34, 5.34), (14.66, 2.66), (12.97, 4.35)]);
        }
        Icon::Tool(Tool::Line) => line(pm, &[(4.0, 16.0), (16.0, 4.0)], 2.0),
        Icon::Tool(Tool::Arrow) => {
            line(pm, &[(16.0, 4.0), (6.0, 14.0)], 2.0);
            fill(pm, &[(4.0, 16.0), (4.5, 9.0), (11.0, 15.5)]);
        }
        Icon::Tool(Tool::Rectangle) => rect(pm, 4.0, 4.0, 12.0, 12.0, false, 2.0),
        Icon::Tool(Tool::Box) => rect(pm, 4.0, 4.0, 12.0, 12.0, true, 0.0),
        Icon::Tool(Tool::Circle) => {
            let (a, b) = (at(3.5, 3.5), at(16.5, 16.5));
            if let Some(path) =
                tiny_skia::Rect::from_ltrb(a.0, a.1, b.0, b.1).and_then(PathBuilder::from_oval)
            {
                pm.stroke_path(&path, &p, &st(2.0), id, None);
            }
        }
        Icon::Tool(Tool::Marker) => {
            fill(pm, &[(6.0, 12.0), (13.0, 3.0), (17.0, 7.0), (8.0, 14.0)]);
            fill(pm, &[(5.0, 13.0), (7.0, 15.0), (5.0, 17.0), (3.0, 17.0)]);
        }
        Icon::Tool(Tool::Text) => {
            line(pm, &[(4.0, 5.0), (16.0, 5.0)], 2.4);
            line(pm, &[(10.0, 5.0), (10.0, 16.0)], 2.4);
        }
        Icon::Tool(Tool::Counter) => {
            let (cc, r) = (at(10.0, 10.0), 7.0 * s / 20.0);
            if let Some(path) = PathBuilder::from_circle(cc.0, cc.1, r) {
                pm.stroke_path(&path, &p, &st(1.8), id, None);
            }
            line(pm, &[(8.5, 8.0), (10.5, 6.5), (10.5, 13.5)], 1.8);
        }
        Icon::Tool(Tool::Pixelate) => {
            for y in 0..4 {
                for x in 0..4 {
                    if (x + y) % 2 == 0 {
                        rect(
                            pm,
                            3.0 + x as f32 * 3.5,
                            3.0 + y as f32 * 3.5,
                            3.5,
                            3.5,
                            true,
                            0.0,
                        );
                    }
                }
            }
        }
        Icon::Tool(Tool::Blur) => {
            // A spot out of focus: a sharp core inside fading rings.
            let c = at(10.0, 10.0);
            for (r, alpha) in [(8.5, 0.22), (6.2, 0.45), (3.6, 1.0)] {
                if let Some(path) = PathBuilder::from_circle(c.0, c.1, r * s / 20.0) {
                    let faded = Color {
                        a: (f32::from(color.a) * alpha) as u8,
                        ..color
                    };
                    pm.fill_path(&path, &paint(faded), FillRule::Winding, id, None);
                }
            }
        }
        Icon::Undo | Icon::Redo => {
            let flip = |x: f32| if icon == Icon::Redo { 20.0 - x } else { x };
            let mut pb = PathBuilder::new();
            let (a, ctl, b) = (at(flip(6.0), 8.0), at(flip(17.0), 6.0), at(flip(13.0), 16.0));
            pb.move_to(a.0, a.1);
            pb.quad_to(ctl.0, ctl.1, b.0, b.1);
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &p, &st(2.0), id, None);
            }
            fill(pm, &[(flip(3.0), 8.0), (flip(8.0), 4.0), (flip(8.0), 12.0)]);
        }
        Icon::Color => {
            let (cc, r) = (at(10.0, 10.0), 6.5 * s / 20.0);
            if let Some(path) = PathBuilder::from_circle(cc.0, cc.1, r) {
                let mut sw = paint(swatch);
                sw.set_color_rgba8(swatch.r, swatch.g, swatch.b, 255);
                pm.fill_path(&path, &sw, FillRule::Winding, id, None);
                pm.stroke_path(&path, &p, &st(1.6), id, None);
            }
        }
        Icon::Copy => {
            rect(pm, 3.5, 6.5, 9.0, 10.0, false, 1.8);
            line(
                pm,
                &[(7.0, 4.0), (7.0, 3.5), (16.5, 3.5), (16.5, 13.0), (15.5, 13.0)],
                1.8,
            );
        }
        Icon::Save => {
            rect(pm, 3.5, 3.5, 13.0, 13.0, false, 1.8);
            rect(pm, 6.5, 3.5, 7.0, 4.5, true, 0.0);
            rect(pm, 6.0, 11.0, 8.0, 5.5, false, 1.6);
        }
        Icon::Close => {
            line(pm, &[(5.0, 5.0), (15.0, 15.0)], 2.2);
            line(pm, &[(15.0, 5.0), (5.0, 15.0)], 2.2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes(w: u32, h: u32) -> Pixmap {
        // Text-like: one-pixel black and white columns.
        let mut pm = Pixmap::new(w, h).expect("pixmap");
        for (i, px) in pm.data_mut().chunks_mut(4).enumerate() {
            let v = if (i % w as usize).is_multiple_of(2) {
                0
            } else {
                255
            };
            px.copy_from_slice(&[v, v, v, 255]);
        }
        pm
    }

    #[test]
    fn pixelate_leaves_uniform_blocks_on_the_layout_grid() {
        let mut pm = stripes(64, 32);
        // Pixmap at layout 100,0, scale 2: blocks of 8 logical px = 16 px, edges at layout
        // multiples of 8 (pixmap x = 0 is layout 100, the first edge at 104 = 8 px).
        let v = View {
            ox: 100.0,
            oy: 0.0,
            k: 2.0,
        };
        let r = tiny_skia::Rect::from_xywh(0.0, 0.0, 64.0, 32.0).expect("rect");
        pixelate(&mut pm, r, v, 8.0, None);
        let at = |x: usize, y: usize| pm.data()[(y * 64 + x) * 4];
        assert!((8..24).all(|x| at(x, 0) == at(8, 0)));
        assert!((8..24).all(|x| at(x, 15) == at(8, 0)));
        // The average of the stripes, not a stripe.
        assert!((120..=135).contains(&at(10, 3)));
    }

    #[test]
    fn blur_keeps_nothing_of_the_text() {
        let mut pm = stripes(96, 48);
        let v = View {
            ox: 0.0,
            oy: 0.0,
            k: 1.0,
        };
        let shape = Shape::Blur {
            a: (0.0, 0.0),
            b: (96.0, 48.0),
            block: blur_block(2.0),
            seed: 7,
        };
        let mut text = Text::new();
        draw_one(&mut pm, &shape, v, &mut text, "sans-serif");
        // Neighbouring columns (black and white before) differ only a little.
        let d = pm.data();
        let row = 20 * 96 * 4;
        let max_step = (0..95)
            .map(|x| (i32::from(d[row + x * 4]) - i32::from(d[row + (x + 1) * 4])).abs())
            .max()
            .expect("a step");
        assert!(max_step < 12, "step {max_step}");
    }

    #[test]
    fn straight_lines_and_squares() {
        let b = straighten((0.0, 0.0), (10.0, 1.0));
        assert!((b.1).abs() < 1e-4 && (b.0 - 10.05).abs() < 0.01);
        let b = straighten((0.0, 0.0), (10.0, 9.0));
        assert!((b.0 - b.1).abs() < 1e-3);
        assert_eq!(square((0.0, 0.0), (10.0, -4.0)), (10.0, -10.0));
    }

    #[test]
    fn keys_pick_tools() {
        assert_eq!(Tool::from_key('b'), Some(Tool::Pixelate));
        assert_eq!(Tool::from_key('u'), Some(Tool::Blur));
        assert_eq!(Tool::from_key('x'), Some(Tool::Box));
        let keys: std::collections::HashSet<char> = Tool::ALL.iter().map(|t| t.key()).collect();
        assert_eq!(keys.len(), Tool::ALL.len());
    }
}
