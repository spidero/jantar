//! Geometry of the screenshot editor, in the layout's logical coordinates (the space
//! `wl_output`'s logical position and size use): the selection, its handles, snapping to
//! monitor edges and where the toolbars go. Nothing here knows about Wayland.

/// A rectangle with its edges (x0 < x1, y0 < y1 once normalized).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x + w as i32,
            y1: y + h as i32,
        }
    }

    /// The rectangle between two corners, in any order.
    pub fn span(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            x0: a.0.min(b.0),
            y0: a.1.min(b.1),
            x1: a.0.max(b.0),
            y1: a.1.max(b.1),
        }
    }

    pub fn w(self) -> i32 {
        self.x1 - self.x0
    }

    pub fn h(self) -> i32 {
        self.y1 - self.y0
    }

    pub fn is_empty(self) -> bool {
        self.w() <= 0 || self.h() <= 0
    }

    pub fn area(self) -> i64 {
        if self.is_empty() {
            0
        } else {
            i64::from(self.w()) * i64::from(self.h())
        }
    }

    pub fn normalized(self) -> Self {
        Self::span((self.x0, self.y0), (self.x1, self.y1))
    }

    pub fn intersect(self, o: Self) -> Option<Self> {
        let r = Self {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        };
        (!r.is_empty()).then_some(r)
    }

    pub fn union(self, o: Self) -> Self {
        Self {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    pub fn contains(self, p: (f64, f64)) -> bool {
        p.0 >= f64::from(self.x0)
            && p.0 < f64::from(self.x1)
            && p.1 >= f64::from(self.y0)
            && p.1 < f64::from(self.y1)
    }

    pub fn inflate(self, d: i32) -> Self {
        Self {
            x0: self.x0 - d,
            y0: self.y0 - d,
            x1: self.x1 + d,
            y1: self.y1 + d,
        }
    }

    pub fn translate(self, dx: i32, dy: i32) -> Self {
        Self {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }
}

/// The bounding box of all monitors.
pub fn bounds(monitors: &[Rect]) -> Option<Rect> {
    monitors.iter().copied().reduce(Rect::union)
}

/// The monitor holding the largest part of `r`; if none touches it, the one nearest to its
/// center.
pub fn main_monitor(r: Rect, monitors: &[Rect]) -> Option<usize> {
    let best = monitors
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.intersect(r).map(|x| (i, x.area())))
        .max_by_key(|&(i, a)| (a, std::cmp::Reverse(i)))
        .map(|(i, _)| i);
    best.or_else(|| {
        let c = ((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2);
        monitors
            .iter()
            .enumerate()
            .min_by_key(|(_, m)| {
                let dx = (m.x0 - c.0).max(c.0 - m.x1).max(0);
                let dy = (m.y0 - c.1).max(c.1 - m.y1).max(0);
                i64::from(dx) * i64::from(dx) + i64::from(dy) * i64::from(dy)
            })
            .map(|(i, _)| i)
    })
}

/// The monitor at point `p`.
pub fn monitor_at(p: (f64, f64), monitors: &[Rect]) -> Option<usize> {
    monitors.iter().position(|m| m.contains(p))
}

/// A part of the selection a drag can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
    /// Inside: the drag moves the selection.
    Inside,
}

impl Handle {
    pub const EDGES: [Handle; 8] = [
        Handle::NW,
        Handle::N,
        Handle::NE,
        Handle::E,
        Handle::SE,
        Handle::S,
        Handle::SW,
        Handle::W,
    ];

    /// Where the handle is drawn on `r`.
    pub fn point(self, r: Rect) -> (f64, f64) {
        let (x0, y0, x1, y1) = (f64::from(r.x0), f64::from(r.y0), f64::from(r.x1), f64::from(r.y1));
        let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        match self {
            Handle::NW => (x0, y0),
            Handle::N => (mx, y0),
            Handle::NE => (x1, y0),
            Handle::E => (x1, my),
            Handle::SE => (x1, y1),
            Handle::S => (mx, y1),
            Handle::SW => (x0, y1),
            Handle::W => (x0, my),
            Handle::Inside => (mx, my),
        }
    }

    /// Which edges it moves: (left, top, right, bottom).
    fn edges(self) -> (bool, bool, bool, bool) {
        match self {
            Handle::N => (false, true, false, false),
            Handle::S => (false, false, false, true),
            Handle::E => (false, false, true, false),
            Handle::W => (true, false, false, false),
            Handle::NE => (false, true, true, false),
            Handle::NW => (true, true, false, false),
            Handle::SE => (false, false, true, true),
            Handle::SW => (true, false, false, true),
            Handle::Inside => (true, true, true, true),
        }
    }

    fn is_corner(self) -> bool {
        matches!(self, Handle::NE | Handle::NW | Handle::SE | Handle::SW)
    }
}

/// The handle (or the inside) of `r` at `p`; `grab` is how far from a handle still takes
/// it (logical px). Handles win over the inside, corners over edges.
pub fn hit(r: Rect, p: (f64, f64), grab: f64) -> Option<Handle> {
    let near = |h: Handle| {
        let q = h.point(r);
        (q.0 - p.0).abs() <= grab && (q.1 - p.1).abs() <= grab
    };
    let corners = [Handle::NW, Handle::NE, Handle::SE, Handle::SW];
    if let Some(h) = corners.into_iter().find(|&h| near(h)) {
        return Some(h);
    }
    if let Some(h) = [Handle::N, Handle::E, Handle::S, Handle::W]
        .into_iter()
        .find(|&h| near(h))
    {
        return Some(h);
    }
    // Anywhere along an edge resizes too, as in Flameshot.
    let inside_x = p.0 >= f64::from(r.x0) - grab && p.0 <= f64::from(r.x1) + grab;
    let inside_y = p.1 >= f64::from(r.y0) - grab && p.1 <= f64::from(r.y1) + grab;
    let edge = |v: f64, e: i32| (v - f64::from(e)).abs() <= grab / 2.0;
    if inside_y && edge(p.0, r.x0) {
        return Some(Handle::W);
    }
    if inside_y && edge(p.0, r.x1) {
        return Some(Handle::E);
    }
    if inside_x && edge(p.1, r.y0) {
        return Some(Handle::N);
    }
    if inside_x && edge(p.1, r.y1) {
        return Some(Handle::S);
    }
    r.contains(p).then_some(Handle::Inside)
}

/// Modifiers while dragging a handle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    /// Resize around the center (the opposite edge moves the other way).
    pub symmetric: bool,
    /// Keep the aspect ratio (corners).
    pub aspect: bool,
}

/// The selection after dragging `handle` of `start` by `(dx, dy)`. A handle dragged past
/// the opposite edge flips the selection. Moving keeps it inside `bounds`.
pub fn drag(start: Rect, handle: Handle, dx: i32, dy: i32, mods: Mods, bounds: Rect) -> Rect {
    if handle == Handle::Inside {
        return keep_inside(start.translate(dx, dy), bounds);
    }
    let (l, t, r, b) = handle.edges();
    let mut out = start;
    if l {
        out.x0 += dx;
        if mods.symmetric {
            out.x1 -= dx;
        }
    }
    if r {
        out.x1 += dx;
        if mods.symmetric {
            out.x0 -= dx;
        }
    }
    if t {
        out.y0 += dy;
        if mods.symmetric {
            out.y1 -= dy;
        }
    }
    if b {
        out.y1 += dy;
        if mods.symmetric {
            out.y0 -= dy;
        }
    }
    if mods.aspect && handle.is_corner() && start.w() > 0 && start.h() > 0 {
        out = keep_aspect(start, out, handle, mods.symmetric);
    }
    clamp(out.normalized(), bounds)
}

/// Fix `out`'s height to `start`'s aspect ratio, anchored at the corner opposite `handle`
/// (or the center).
fn keep_aspect(start: Rect, out: Rect, handle: Handle, symmetric: bool) -> Rect {
    let ratio = f64::from(start.h()) / f64::from(start.w());
    let w = f64::from((out.x1 - out.x0).abs());
    let h = (w * ratio).round() as i32;
    let mut r = out;
    // The vertical direction follows the drag (a flip keeps the sign).
    let down = match handle {
        Handle::SE | Handle::SW => out.y1 >= out.y0,
        _ => out.y0 <= out.y1,
    };
    if symmetric {
        let cy = (start.y0 + start.y1) / 2;
        r.y0 = cy - h / 2;
        r.y1 = r.y0 + h;
    } else if matches!(handle, Handle::SE | Handle::SW) {
        r.y1 = if down { r.y0 + h } else { r.y0 - h };
    } else {
        r.y0 = if down { r.y1 - h } else { r.y1 + h };
    }
    r
}

/// `r` cut to `bounds` (at least one pixel).
pub fn clamp(r: Rect, bounds: Rect) -> Rect {
    let x0 = r.x0.clamp(bounds.x0, bounds.x1 - 1);
    let y0 = r.y0.clamp(bounds.y0, bounds.y1 - 1);
    Rect {
        x0,
        y0,
        x1: r.x1.clamp(x0 + 1, bounds.x1),
        y1: r.y1.clamp(y0 + 1, bounds.y1),
    }
}

/// `r` moved (not resized) to lie inside `bounds` where it fits.
pub fn keep_inside(r: Rect, bounds: Rect) -> Rect {
    let dx = if r.x0 < bounds.x0 {
        bounds.x0 - r.x0
    } else if r.x1 > bounds.x1 {
        (bounds.x1 - r.x1).max(bounds.x0 - r.x0)
    } else {
        0
    };
    let dy = if r.y0 < bounds.y0 {
        bounds.y0 - r.y0
    } else if r.y1 > bounds.y1 {
        (bounds.y1 - r.y1).max(bounds.y0 - r.y0)
    } else {
        0
    };
    clamp(r.translate(dx, dy), bounds)
}

/// A coordinate pulled to the nearest monitor edge within `dist` (logical px).
pub fn snap(v: i32, edges: impl Iterator<Item = i32>, dist: i32) -> i32 {
    edges
        .filter(|e| (e - v).abs() <= dist)
        .min_by_key(|e| (e - v).abs())
        .unwrap_or(v)
}

/// A point snapped to the monitors' edges on each axis.
pub fn snap_point(p: (i32, i32), monitors: &[Rect], dist: i32) -> (i32, i32) {
    (
        snap(p.0, monitors.iter().flat_map(|m| [m.x0, m.x1]), dist),
        snap(p.1, monitors.iter().flat_map(|m| [m.y0, m.y1]), dist),
    )
}

/// The edges of `r` that `handle` moves, snapped to monitor edges.
pub fn snap_edges(r: Rect, handle: Handle, monitors: &[Rect], dist: i32) -> Rect {
    let xs = || monitors.iter().flat_map(|m| [m.x0, m.x1]);
    let ys = || monitors.iter().flat_map(|m| [m.y0, m.y1]);
    let mut out = r;
    let (l, t, rr, b) = handle.edges();
    if handle == Handle::Inside {
        // A moved selection snaps by whichever edge is closer.
        let dx0 = snap(r.x0, xs(), dist) - r.x0;
        let dx1 = snap(r.x1, xs(), dist) - r.x1;
        let dy0 = snap(r.y0, ys(), dist) - r.y0;
        let dy1 = snap(r.y1, ys(), dist) - r.y1;
        let pick = |a: i32, b: i32| match (a, b) {
            (0, b) => b,
            (a, 0) => a,
            (a, b) if a.abs() <= b.abs() => a,
            (_, b) => b,
        };
        return r.translate(pick(dx0, dx1), pick(dy0, dy1));
    }
    if l {
        out.x0 = snap(r.x0, xs(), dist);
    }
    if rr {
        out.x1 = snap(r.x1, xs(), dist);
    }
    if t {
        out.y0 = snap(r.y0, ys(), dist);
    }
    if b {
        out.y1 = snap(r.y1, ys(), dist);
    }
    out
}

/// Where the two toolbars go: the tools (a row, `tools` big) and the actions (a column,
/// `actions` big), around `sel`, on monitor `m`, `gap` apart from the selection. Each comes
/// out inside `m`: under (or above, or inside) the selection for the tools; right of it
/// (or left, or inside) for the actions.
pub fn place_bars(sel: Rect, m: Rect, tools: (i32, i32), actions: (i32, i32), gap: i32) -> (Rect, Rect) {
    // The visible part of the selection on this monitor.
    let vis = sel.intersect(m).unwrap_or(sel);
    let fit_x = |w: i32, cx: i32| (cx - w / 2).clamp(m.x0 + gap, (m.x1 - w - gap).max(m.x0 + gap));
    let fit_y = |h: i32, cy: i32| (cy - h / 2).clamp(m.y0 + gap, (m.y1 - h - gap).max(m.y0 + gap));
    let (tw, th) = tools;
    let tx = fit_x(tw, (vis.x0 + vis.x1) / 2);
    let ty = if vis.y1 + gap + th + gap <= m.y1 {
        vis.y1 + gap
    } else if vis.y0 - gap - th - gap >= m.y0 {
        vis.y0 - gap - th
    } else {
        // Inside, along the bottom edge.
        (vis.y1 - gap - th).max(m.y0 + gap)
    };
    let (aw, ah) = actions;
    let ay = fit_y(ah, (vis.y0 + vis.y1) / 2);
    let ax = if vis.x1 + gap + aw + gap <= m.x1 {
        vis.x1 + gap
    } else if vis.x0 - gap - aw - gap >= m.x0 {
        vis.x0 - gap - aw
    } else {
        (vis.x1 - gap - aw).max(m.x0 + gap)
    };
    let tools = Rect::new(tx, ty, tw.max(0) as u32, th.max(0) as u32);
    let mut actions = Rect::new(ax, ay, aw.max(0) as u32, ah.max(0) as u32);
    // Both inside: keep the actions above the tools.
    if actions.intersect(tools).is_some() {
        let up = tools.y0 - gap - ah;
        actions = actions.translate(0, up.max(m.y0 + gap) - actions.y0);
    }
    (tools, actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two monitors side by side: 1920×1080 at 0,0 and 1280×1024 at 1920,0 (a gap
    /// below the second).
    fn two() -> Vec<Rect> {
        vec![Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1280, 1024)]
    }

    #[test]
    fn bounds_of_monitors() {
        let m = two();
        assert_eq!(bounds(&m), Some(Rect::new(0, 0, 3200, 1080)));
    }

    #[test]
    fn main_monitor_takes_the_larger_part() {
        let m = two();
        assert_eq!(main_monitor(Rect::new(1800, 100, 200, 100), &m), Some(0));
        assert_eq!(main_monitor(Rect::new(1880, 100, 200, 100), &m), Some(1));
        // In the gap below the second: the nearest.
        assert_eq!(main_monitor(Rect::new(2500, 1050, 20, 20), &m), Some(1));
    }

    #[test]
    fn handles_are_found() {
        let r = Rect::new(100, 100, 200, 100);
        assert_eq!(hit(r, (101.0, 99.0), 6.0), Some(Handle::NW));
        assert_eq!(hit(r, (200.0, 100.0), 6.0), Some(Handle::N));
        assert_eq!(hit(r, (300.0, 200.0), 6.0), Some(Handle::SE));
        assert_eq!(hit(r, (120.0, 199.0), 6.0), Some(Handle::S));
        assert_eq!(hit(r, (150.0, 150.0), 6.0), Some(Handle::Inside));
        assert_eq!(hit(r, (50.0, 150.0), 6.0), None);
    }

    #[test]
    fn resizing_from_each_side() {
        let b = Rect::new(0, 0, 1000, 1000);
        let r = Rect::new(100, 100, 200, 100);
        let m = Mods::default();
        assert_eq!(drag(r, Handle::E, 50, 9, m, b), Rect::new(100, 100, 250, 100));
        assert_eq!(drag(r, Handle::N, 9, -20, m, b), Rect::new(100, 80, 200, 120));
        assert_eq!(drag(r, Handle::SW, -10, 10, m, b), Rect::new(90, 100, 210, 110));
        // Past the opposite edge: flipped.
        assert_eq!(drag(r, Handle::E, -250, 0, m, b), Rect::new(50, 100, 50, 100));
    }

    #[test]
    fn symmetric_and_aspect() {
        let b = Rect::new(0, 0, 1000, 1000);
        let r = Rect::new(100, 100, 200, 100);
        let sym = Mods {
            symmetric: true,
            aspect: false,
        };
        assert_eq!(drag(r, Handle::E, 10, 0, sym, b), Rect::new(90, 100, 220, 100));
        let asp = Mods {
            symmetric: false,
            aspect: true,
        };
        // Twice as wide as high stays so.
        assert_eq!(drag(r, Handle::SE, 100, 3, asp, b), Rect::new(100, 100, 300, 150));
        assert_eq!(drag(r, Handle::NW, -100, 0, asp, b), Rect::new(0, 50, 300, 150));
    }

    #[test]
    fn moving_stays_inside() {
        let b = bounds(&two()).expect("bounds");
        let r = Rect::new(100, 100, 200, 100);
        assert_eq!(
            drag(r, Handle::Inside, -500, 0, Mods::default(), b),
            Rect::new(0, 100, 200, 100)
        );
        assert_eq!(
            drag(r, Handle::Inside, 5000, 5000, Mods::default(), b),
            Rect::new(3000, 980, 200, 100)
        );
        // Monitors left of and above 0,0.
        let neg = Rect::new(-1920, -200, 3840, 1280);
        assert_eq!(
            drag(r, Handle::Inside, -3000, -400, Mods::default(), neg),
            Rect::new(-1920, -200, 200, 100)
        );
    }

    #[test]
    fn snapping_to_monitor_edges() {
        let m = two();
        assert_eq!(snap_point((1915, 3), &m, 8), (1920, 0));
        assert_eq!(snap_point((1000, 500), &m, 8), (1000, 500));
        let r = Rect::new(1700, 6, 216, 500);
        assert_eq!(snap_edges(r, Handle::SE, &m, 8), Rect::new(1700, 6, 220, 500));
        // Moved: the nearer edge on each axis snaps (right to 1920, top to 0).
        assert_eq!(snap_edges(r, Handle::Inside, &m, 8), Rect::new(1704, 0, 216, 500));
    }

    #[test]
    fn toolbars_under_beside_and_inside() {
        let m = Rect::new(0, 0, 1920, 1080);
        let (t, a) = place_bars(Rect::new(500, 300, 400, 200), m, (600, 40), (40, 160), 8);
        assert_eq!((t.x0, t.y0), (400, 508));
        assert_eq!((a.x0, a.y0), (908, 320));
        // At the bottom: above.
        let (t, _) = place_bars(Rect::new(500, 900, 400, 170), m, (600, 40), (40, 160), 8);
        assert_eq!(t.y0, 900 - 8 - 40);
        // The whole monitor: both inside and apart.
        let (t, a) = place_bars(m, m, (600, 40), (40, 160), 8);
        assert!(m.intersect(t) == Some(t) && m.intersect(a) == Some(a));
        assert!(t.intersect(a).is_none());
        // Near the left edge: the bar is kept on the monitor.
        let (t, _) = place_bars(Rect::new(0, 300, 50, 50), m, (600, 40), (40, 160), 8);
        assert_eq!(t.x0, 8);
    }

    #[test]
    fn toolbars_stay_on_their_monitor() {
        // A selection crossing into the second monitor, mostly on it.
        let mons = two();
        let sel = Rect::new(1800, 400, 600, 300);
        let i = main_monitor(sel, &mons).expect("monitor");
        assert_eq!(i, 1);
        let (t, a) = place_bars(sel, mons[i], (700, 40), (40, 160), 8);
        assert_eq!(mons[i].intersect(t), Some(t));
        assert_eq!(mons[i].intersect(a), Some(a));
    }
}
