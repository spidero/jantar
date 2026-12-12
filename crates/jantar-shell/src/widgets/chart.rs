//! Small charts for plugin views: a level meter and a graph of recent values.
//! Used on the panel and on desktop tiles.

use jantar_config::Color;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

fn paint(c: Color, alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, (f32::from(c.a) * alpha) as u8);
    p.anti_alias = true;
    p
}

/// A horizontal bar `(x, y, w, h)` filled to `value` (0..1): track in `fg`, level in `accent`.
pub fn meter(
    pixmap: &mut Pixmap,
    (x, y, w, h): (f32, f32, f32, f32),
    value: f32,
    fg: Color,
    accent: Color,
    dim: bool,
) {
    let fade = if dim { 0.45 } else { 1.0 };
    let r = h / 2.0;
    let pill = |x: f32, w: f32| {
        let mut pb = PathBuilder::new();
        if w <= 2.0 * r {
            pb.push_circle(x + r, y + r, r);
        } else {
            pb.move_to(x + r, y);
            pb.line_to(x + w - r, y);
            pb.quad_to(x + w, y, x + w, y + r);
            pb.quad_to(x + w, y + h, x + w - r, y + h);
            pb.line_to(x + r, y + h);
            pb.quad_to(x, y + h, x, y + r);
            pb.quad_to(x, y, x + r, y);
            pb.close();
        }
        pb.finish()
    };
    if let Some(track) = pill(x, w) {
        pixmap.fill_path(
            &track,
            &paint(fg, 0.2 * fade),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let filled = (w * value.clamp(0.0, 1.0)).max(h);
    if value > 0.0
        && let Some(level) = pill(x, filled)
    {
        pixmap.fill_path(
            &level,
            &paint(accent, fade),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// An area graph of `values` (0..1, oldest first) in `(x, y, w, h)`: newest on the right.
pub fn graph(
    pixmap: &mut Pixmap,
    (x, y, w, h): (f32, f32, f32, f32),
    values: &[f32],
    accent: Color,
    dim: bool,
) {
    let fade = if dim { 0.45 } else { 1.0 };
    if let Some(r) = Rect::from_xywh(x, y + h - 1.0, w, 1.0) {
        pixmap.fill_rect(r, &paint(accent, 0.3 * fade), Transform::identity(), None);
    }
    if values.len() < 2 {
        return;
    }
    let step = w / (values.len() - 1) as f32;
    let point = |i: usize, v: f32| (x + i as f32 * step, y + h - v.clamp(0.0, 1.0) * h);
    let points: Vec<(f32, f32)> = values.iter().enumerate().map(|(i, v)| point(i, *v)).collect();
    let mut line = PathBuilder::new();
    let mut area = PathBuilder::new();
    area.move_to(x, y + h);
    for (i, (px, py)) in points.iter().enumerate() {
        if i == 0 {
            line.move_to(*px, *py);
        } else {
            line.line_to(*px, *py);
        }
        area.line_to(*px, *py);
    }
    area.line_to(x + w, y + h);
    area.close();
    let Some(line) = line.finish() else { return };
    if let Some(area) = area.finish() {
        pixmap.fill_path(
            &area,
            &paint(accent, 0.3 * fade),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let stroke = Stroke {
        width: (h / 14.0).clamp(1.0, 2.5),
        ..Stroke::default()
    };
    pixmap.stroke_path(&line, &paint(accent, fade), &stroke, Transform::identity(), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_inside_its_box() {
        let mut pm = Pixmap::new(40, 20).expect("a pixmap");
        let c = Color {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        };
        graph(&mut pm, (10.0, 5.0, 20.0, 10.0), &[0.0, 1.0, 0.5], c, false);
        meter(&mut pm, (10.0, 16.0, 20.0, 3.0), 0.5, c, c, false);
        let painted = |x: u32, y: u32| pm.pixel(x, y).is_some_and(|p| p.alpha() > 0);
        assert!(painted(20, 8));
        assert!(!painted(2, 2) && !painted(38, 2));
        // The meter's level reaches the middle, the track the end.
        assert!(painted(15, 17) && painted(28, 17));
    }
}
