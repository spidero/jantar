//! The panel's edit mode: outlines of the widgets, dragging a widget to another place,
//! a remove button on the widget under the pointer, a handle on the inner side for the
//! thickness, and three buttons at the end of the panel (add, settings, done). Dragging a
//! widget far off the panel moves the panel to the screen edge it is dropped at.
//!
//! The panel keeps this state; the shell turns the `EditEvent`s into `jantar.toml`
//! changes (the panel is then rebuilt from the reloaded configuration).

use jantar_config::{Color, Edge, Theme};
use jantar_ui::Rect;
use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// Thickness of the grab area on the inner side (logical px).
const HANDLE: f32 = 6.0;
/// Radius of a widget's remove button (logical px).
const REMOVE_R: f32 = 7.0;

/// What the shell is asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum EditEvent {
    /// Take the widget at `from` out and put it back at `to` (an index in the list
    /// without it).
    Move {
        from: usize,
        to: usize,
    },
    Remove(usize),
    /// The "add" button: a menu of widgets at this place (logical rect on the panel).
    Add((f64, f64, f64, f64)),
    Settings,
    Done,
    /// The new thickness (logical px).
    Thickness(u32),
    /// A widget was dropped off the panel at this point (logical px, relative to the
    /// panel's surface): move the panel to the nearest screen edge.
    Drop((f64, f64)),
}

/// The buttons at the end of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Add,
    Settings,
    Done,
}

const CONTROLS: [Control; 3] = [Control::Add, Control::Settings, Control::Done];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    Control(Control),
    Handle,
    Remove(usize),
    Widget(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// A widget, with the pointer's position (device px).
    Widget { index: usize, at: (f32, f32) },
    /// The thickness handle: where the press was (device px) and the size then (logical).
    Thickness { from: (f32, f32), size: u32, now: u32 },
}

pub struct Edit {
    edge: Edge,
    hovered: Option<Hit>,
    pressed: Option<Hit>,
    drag: Option<Drag>,
    /// Places of the end buttons (device px), set by the last layout.
    controls: [Rect; 3],
    /// The panel's bar (device px): the surface without the room for magnified icons.
    bar: Rect,
}

impl Edit {
    pub fn new(edge: Edge) -> Self {
        Self {
            edge,
            hovered: None,
            pressed: None,
            drag: None,
            controls: [Rect::default(); 3],
            bar: Rect::default(),
        }
    }

    /// Length of the end buttons along the panel (logical px), for the layout.
    pub fn controls_len(thickness: u32) -> u32 {
        thickness * 3
    }

    /// The bar's place (device px) and the end buttons after `start` (device px along it).
    pub fn place(&mut self, bar: Rect, start: u32) {
        self.bar = bar;
        let horizontal = self.horizontal();
        let cross = if horizontal { bar.h } else { bar.w };
        for (i, r) in self.controls.iter_mut().enumerate() {
            let a = start + cross * i as u32;
            *r = if horizontal {
                Rect {
                    x: a,
                    y: bar.y,
                    w: cross,
                    h: cross,
                }
            } else {
                Rect {
                    x: bar.x,
                    y: a,
                    w: cross,
                    h: cross,
                }
            };
        }
    }

    fn horizontal(&self) -> bool {
        self.edge.is_horizontal()
    }

    /// What is at (`x`, `y`) (device px); `rects` are the widgets' places.
    fn hit(&self, rects: &[Rect], f: f32, x: f32, y: f32) -> Option<Hit> {
        let inside = |r: &Rect| {
            r.w > 0 && x >= r.x as f32 && x < (r.x + r.w) as f32 && y >= r.y as f32 && y < (r.y + r.h) as f32
        };
        if let Some(i) = self.controls.iter().position(inside) {
            return Some(Hit::Control(CONTROLS[i]));
        }
        // The remove button of the hovered widget first: it overlaps the handle strip.
        if let Some(Hit::Widget(i) | Hit::Remove(i)) = self.hovered
            && let Some(&r) = rects.get(i)
            && inside(&r)
        {
            let (cx, cy) = remove_center(r, f);
            let rr = REMOVE_R * f;
            if (x - cx).powi(2) + (y - cy).powi(2) <= rr * rr {
                return Some(Hit::Remove(i));
            }
        }
        let b = self.bar;
        let (x0, y0, x1, y1) = (b.x as f32, b.y as f32, (b.x + b.w) as f32, (b.y + b.h) as f32);
        let grab = HANDLE * f;
        let on_handle = match self.edge {
            Edge::Bottom => y < y0 + grab,
            Edge::Top => y >= y1 - grab,
            Edge::Left => x >= x1 - grab,
            Edge::Right => x < x0 + grab,
        };
        if on_handle && x >= x0 && y >= y0 && x < x1 && y < y1 {
            return Some(Hit::Handle);
        }
        rects.iter().position(inside).map(Hit::Widget)
    }

    /// The pointer moved (`pos` device px; outside the surface while a button is held).
    /// True when the panel should be redrawn.
    pub fn motion(&mut self, rects: &[Rect], f: f32, pos: (f32, f32)) -> bool {
        let before = (self.hovered, self.drag);
        match &mut self.drag {
            Some(Drag::Widget { at, .. }) => *at = pos,
            Some(Drag::Thickness { from, size: s0, now }) => {
                let d = match self.edge {
                    Edge::Bottom => from.1 - pos.1,
                    Edge::Top => pos.1 - from.1,
                    Edge::Left => pos.0 - from.0,
                    Edge::Right => from.0 - pos.0,
                } / f;
                // The bounds of panel.size in jantar.toml.
                *now = (*s0 as f32 + d).round().clamp(16.0, 200.0) as u32;
            }
            None => {
                // A press on a widget becomes a drag once the pointer moves.
                if let Some(Hit::Widget(i)) = self.pressed {
                    self.drag = Some(Drag::Widget { index: i, at: pos });
                } else {
                    self.hovered = self.hit(rects, f, pos.0, pos.1);
                }
            }
        }
        before != (self.hovered, self.drag)
    }

    pub fn leave(&mut self) -> bool {
        let changed = self.hovered.is_some();
        if self.drag.is_none() {
            self.hovered = None;
        }
        changed
    }

    /// A left press at `pos`; `thickness` is the panel's current one (logical px).
    pub fn press(&mut self, rects: &[Rect], f: f32, pos: (f32, f32), thickness: u32) -> bool {
        let hit = self.hit(rects, f, pos.0, pos.1);
        self.pressed = hit;
        if hit == Some(Hit::Handle) {
            self.drag = Some(Drag::Thickness {
                from: pos,
                size: thickness,
                now: thickness,
            });
        }
        true
    }

    /// The left button went up: what to do.
    pub fn release(&mut self, rects: &[Rect], f: f32, pos: (f32, f32)) -> Option<EditEvent> {
        let pressed = self.pressed.take();
        let drag = self.drag.take();
        let l = |v: u32| f64::from(v) / f64::from(f);
        match drag {
            Some(Drag::Widget { index, at }) => {
                let b = self.bar;
                let (cross, off) = if self.horizontal() {
                    let (y0, y1) = (b.y as f32, (b.y + b.h) as f32);
                    (b.h as f32, if at.1 < y0 { y0 - at.1 } else { at.1 - y1 })
                } else {
                    let (x0, x1) = (b.x as f32, (b.x + b.w) as f32);
                    (b.w as f32, if at.0 < x0 { x0 - at.0 } else { at.0 - x1 })
                };
                if off > cross * 1.5 {
                    return Some(EditEvent::Drop((f64::from(at.0 / f), f64::from(at.1 / f))));
                }
                let to = insertion(rects, index, self.along(at), self.horizontal());
                (to != index).then_some(EditEvent::Move { from: index, to })
            }
            Some(Drag::Thickness { size, now, .. }) => (now != size).then_some(EditEvent::Thickness(now)),
            None => {
                let hit = self.hit(rects, f, pos.0, pos.1);
                if hit != pressed {
                    return None;
                }
                match hit? {
                    Hit::Control(Control::Add) => {
                        let r = self.controls[0];
                        Some(EditEvent::Add((l(r.x), l(r.y), l(r.w), l(r.h))))
                    }
                    Hit::Control(Control::Settings) => Some(EditEvent::Settings),
                    Hit::Control(Control::Done) => Some(EditEvent::Done),
                    Hit::Remove(i) => Some(EditEvent::Remove(i)),
                    Hit::Handle | Hit::Widget(_) => None,
                }
            }
        }
    }

    fn along(&self, p: (f32, f32)) -> f32 {
        if self.horizontal() { p.0 } else { p.1 }
    }

    /// The thickness being dragged to, if any (logical px).
    pub fn dragged_thickness(&self) -> Option<u32> {
        match self.drag {
            Some(Drag::Thickness { now, .. }) => Some(now),
            _ => None,
        }
    }

    /// Draw the outlines, the marks and the end buttons over the drawn widgets.
    pub fn draw(&self, pm: &mut Pixmap, theme: &Theme, rects: &[Rect], f: f32) {
        let accent = theme.accent;
        let horizontal = self.horizontal();
        let line = f.round().max(1.0);
        let dragged = match self.drag {
            Some(Drag::Widget { index, .. }) => Some(index),
            _ => None,
        };
        let hovered = match self.hovered {
            Some(Hit::Widget(i) | Hit::Remove(i)) => Some(i),
            _ => None,
        };
        for (i, r) in rects.iter().enumerate() {
            if r.w == 0 || r.h == 0 {
                continue;
            }
            let inset = 2.0 * f;
            let (x, y, w, h) = (
                r.x as f32 + inset,
                r.y as f32 + inset,
                r.w as f32 - 2.0 * inset,
                r.h as f32 - 2.0 * inset,
            );
            if dragged == Some(i) {
                fill(pm, x, y, w, h, with_alpha(accent, 90));
            } else if hovered == Some(i) && dragged.is_none() {
                fill(pm, x, y, w, h, with_alpha(accent, 40));
            }
            outline(pm, x, y, w, h, line, with_alpha(accent, 170));
        }
        // The remove button on the widget under the pointer.
        if let Some(i) = hovered.filter(|_| dragged.is_none())
            && let Some(&r) = rects.get(i)
        {
            let (cx, cy) = remove_center(r, f);
            let strong = self.hovered == Some(Hit::Remove(i));
            circle(
                pm,
                cx,
                cy,
                REMOVE_R * f,
                with_alpha(accent, if strong { 255 } else { 200 }),
            );
            let d = 3.0 * f;
            let bg = theme.background;
            lines(
                pm,
                &[
                    ((cx - d, cy - d), (cx + d, cy + d)),
                    ((cx - d, cy + d), (cx + d, cy - d)),
                ],
                1.6 * f,
                bg,
            );
        }
        // Where a dragged widget would go.
        if let Some(Drag::Widget { index, at }) = self.drag {
            let to = insertion(rects, index, self.along(at), horizontal);
            if let Some(pos) = marker(rects, index, to, horizontal) {
                let t = 3.0 * f;
                let b = self.bar;
                if horizontal {
                    fill(pm, pos as f32 - t / 2.0, b.y as f32, t, b.h as f32, accent);
                } else {
                    fill(pm, b.x as f32, pos as f32 - t / 2.0, b.w as f32, t, accent);
                }
            }
        }
        // The thickness handle along the inner side.
        let strong = matches!(self.hovered, Some(Hit::Handle)) || self.dragged_thickness().is_some();
        let g = 3.0 * f;
        let alpha = if strong { 230 } else { 110 };
        let b = self.bar;
        let (bx, by, bw, bh) = (b.x as f32, b.y as f32, b.w as f32, b.h as f32);
        match self.edge {
            Edge::Bottom => fill(pm, bx, by, bw, g, with_alpha(accent, alpha)),
            Edge::Top => fill(pm, bx, by + bh - g, bw, g, with_alpha(accent, alpha)),
            Edge::Left => fill(pm, bx + bw - g, by, g, bh, with_alpha(accent, alpha)),
            Edge::Right => fill(pm, bx, by, g, bh, with_alpha(accent, alpha)),
        }
        // The end buttons.
        for (c, r) in CONTROLS.iter().zip(self.controls) {
            if r.w == 0 {
                continue;
            }
            let inset = 4.0 * f;
            let (x, y, w, h) = (
                r.x as f32 + inset,
                r.y as f32 + inset,
                r.w as f32 - 2.0 * inset,
                r.h as f32 - 2.0 * inset,
            );
            let hot = self.hovered == Some(Hit::Control(*c));
            let (bg, fg) = match (c, hot) {
                (Control::Done, _) => (with_alpha(accent, if hot { 255 } else { 220 }), theme.background),
                (_, true) => (with_alpha(accent, 110), theme.foreground),
                (_, false) => (with_alpha(accent, 56), theme.foreground),
            };
            fill(pm, x, y, w, h, bg);
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let s = w.min(h) * 0.28;
            let width = 2.0 * f;
            match c {
                Control::Add => lines(
                    pm,
                    &[((cx - s, cy), (cx + s, cy)), ((cx, cy - s), (cx, cy + s))],
                    width,
                    fg,
                ),
                Control::Done => lines(
                    pm,
                    &[
                        ((cx - s, cy), (cx - s * 0.3, cy + s * 0.7)),
                        ((cx - s * 0.3, cy + s * 0.7), (cx + s, cy - s * 0.6)),
                    ],
                    width,
                    fg,
                ),
                // Settings: three slider lines with knobs.
                Control::Settings => {
                    for (k, dy) in [-0.7f32, 0.0, 0.7].into_iter().enumerate() {
                        let ly = cy + dy * s;
                        lines(pm, &[((cx - s, ly), (cx + s, ly))], 1.4 * f, fg);
                        let kx = cx + [-0.4f32, 0.5, -0.1][k] * s;
                        circle(pm, kx, ly, 2.2 * f, fg);
                    }
                }
            }
        }
    }
}

/// Middle of a widget's remove button: inside the widget, at its top right corner.
fn remove_center(r: Rect, f: f32) -> (f32, f32) {
    let m = (REMOVE_R + 2.0) * f;
    ((r.x + r.w) as f32 - m, r.y as f32 + m)
}

/// Where the dragged widget `from` goes for a pointer at `p` along the panel: the number
/// of other widgets whose middle is before `p`.
/// The result is an index in the list without `from`, hidden widgets (no room on a short
/// panel) included: the place before the first shown widget whose middle is after `p`.
fn insertion(rects: &[Rect], from: usize, p: f32, horizontal: bool) -> usize {
    let others: Vec<&Rect> = rects
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != from)
        .map(|(_, r)| r)
        .collect();
    others
        .iter()
        .position(|r| {
            let mid = if horizontal {
                r.x as f32 + r.w as f32 / 2.0
            } else {
                r.y as f32 + r.h as f32 / 2.0
            };
            r.w > 0 && r.h > 0 && mid >= p
        })
        .unwrap_or(others.len())
}

/// Position (device px along the panel) of the gap before the `to`-th other widget.
fn marker(rects: &[Rect], from: usize, to: usize, horizontal: bool) -> Option<u32> {
    let others: Vec<Rect> = rects
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != from)
        .map(|(_, r)| *r)
        .collect();
    let shown = |r: &&Rect| r.w > 0 && r.h > 0;
    let start = |r: &Rect| if horizontal { r.x } else { r.y };
    let end = |r: &Rect| if horizontal { r.x + r.w } else { r.y + r.h };
    let before = others[..to.min(others.len())].iter().rev().find(shown);
    let after = others.get(to..).and_then(|rest| rest.iter().find(shown));
    match (before, after) {
        (Some(a), Some(b)) => Some((end(a) + start(b)) / 2),
        (None, Some(b)) => Some(start(b)),
        (Some(a), None) => Some(end(a)),
        (None, None) => None,
    }
}

fn with_alpha(c: Color, a: u8) -> Color {
    Color { a, ..c }
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

fn fill(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, c: Color) {
    if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        pm.fill_rect(r, &paint(c), Transform::identity(), None);
    }
}

fn outline(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, t: f32, c: Color) {
    fill(pm, x, y, w, t, c);
    fill(pm, x, y + h - t, w, t, c);
    fill(pm, x, y, t, h, c);
    fill(pm, x + w - t, y, t, h, c);
}

fn circle(pm: &mut Pixmap, x: f32, y: f32, r: f32, c: Color) {
    if let Some(p) = PathBuilder::from_circle(x, y, r) {
        pm.fill_path(&p, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

/// A line from one point to another.
type Segment = ((f32, f32), (f32, f32));

fn lines(pm: &mut Pixmap, segs: &[Segment], width: f32, c: Color) {
    let mut pb = PathBuilder::new();
    for (a, b) in segs {
        pb.move_to(a.0, a.1);
        pb.line_to(b.0, b.1);
    }
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(widths: &[u32]) -> Vec<Rect> {
        let mut x = 0;
        widths
            .iter()
            .map(|&w| {
                let r = Rect { x, y: 0, w, h: 40 };
                x += w;
                r
            })
            .collect()
    }

    #[test]
    fn a_dragged_widget_goes_between_the_middles() {
        let rects = row(&[40, 100, 40, 40]);
        // Widget 0 dragged to just after the middle of widget 1 (90): one other before.
        assert_eq!(insertion(&rects, 0, 95.0, true), 1);
        // Widget 3 dragged to the very start.
        assert_eq!(insertion(&rects, 3, 5.0, true), 0);
        // Widget 1 dragged past the end.
        assert_eq!(insertion(&rects, 1, 500.0, true), 3);
        assert_eq!(marker(&rects, 3, 0, true), Some(0));
        assert_eq!(marker(&rects, 0, 3, true), Some(220));
        // A hidden widget (no room) keeps its index: the index and the marker agree
        // (dropping widget 3 after widget 0 goes after the hidden widget 1, at the gap
        // between widgets 0 and 2).
        let mut rects = row(&[40, 100, 40, 40]);
        rects[1].w = 0;
        assert_eq!(insertion(&rects, 3, 45.0, true), 2);
        assert_eq!(marker(&rects, 3, 2, true), Some(90));
    }
}
