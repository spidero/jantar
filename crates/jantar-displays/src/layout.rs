//! Arranging monitors: where a dragged monitor lands next to the others.

/// A monitor in the global space: x, y, width, height (logical px).
pub type Rect = (i32, i32, i32, i32);

/// Place monitor `moved` (dropped with its top-left corner at `drop`) against an edge of
/// another monitor: left, right, above or below it, aligned to its top or left edge,
/// whichever is closest to `drop` and does not overlap anything. The result is shifted
/// so the layout starts at (0, 0). Returns the new top-left corners of all monitors.
pub fn snap(rects: &[Rect], moved: usize, drop: (i32, i32)) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = rects.iter().map(|r| (r.0, r.1)).collect();
    let Some(&(_, _, w, h)) = rects.get(moved) else {
        return out;
    };
    let others: Vec<Rect> = rects
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != moved)
        .map(|(_, r)| *r)
        .collect();
    let candidates = others.iter().flat_map(|&(ox, oy, ow, oh)| {
        [
            (ox + ow, oy),          // right of it, tops aligned
            (ox - w, oy),           // left of it
            (ox, oy + oh),          // below it, left edges aligned
            (ox, oy - h),           // above it
            (ox + ow, oy + oh - h), // right, bottoms aligned
            (ox - w, oy + oh - h),  // left, bottoms aligned
        ]
    });
    let free = |&(x, y): &(i32, i32)| !others.iter().any(|o| overlaps((x, y, w, h), *o));
    let dist = |&(x, y): &(i32, i32)| {
        let (dx, dy) = (i64::from(x - drop.0), i64::from(y - drop.1));
        dx * dx + dy * dy
    };
    if let Some(best) = candidates.filter(free).min_by_key(dist) {
        out[moved] = best;
    }
    normalize(&mut out);
    out
}

/// Shift all corners so the smallest x and y are 0.
pub fn normalize(corners: &mut [(i32, i32)]) {
    let x0 = corners.iter().map(|c| c.0).min().unwrap_or(0);
    let y0 = corners.iter().map(|c| c.1).min().unwrap_or(0);
    for c in corners {
        *c = (c.0 - x0, c.1 - y0);
    }
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Rect = (0, 0, 1920, 1080);
    const B: Rect = (1920, 0, 1920, 1080);

    #[test]
    fn dragging_the_right_monitor_to_the_left_swaps_them() {
        // B dropped a bit left of A: B goes left, then everything shifts to start at 0.
        assert_eq!(snap(&[A, B], 1, (-1700, 40)), vec![(1920, 0), (0, 0)]);
    }

    #[test]
    fn dropping_near_its_place_keeps_the_layout() {
        assert_eq!(snap(&[A, B], 1, (1850, -30)), vec![(0, 0), (1920, 0)]);
    }

    #[test]
    fn above_and_below() {
        assert_eq!(snap(&[A, B], 1, (100, -900)), vec![(0, 1080), (0, 0)]);
        assert_eq!(snap(&[A, B], 1, (100, 1000)), vec![(0, 0), (0, 1080)]);
    }

    #[test]
    fn different_heights_align_tops_or_bottoms() {
        let small = (1920, 0, 1280, 720);
        // Dropped low on the right: bottoms aligned.
        assert_eq!(snap(&[A, small], 1, (1920, 400)), vec![(0, 0), (1920, 360)]);
        // Dropped high: tops aligned.
        assert_eq!(snap(&[A, small], 1, (1920, 20)), vec![(0, 0), (1920, 0)]);
    }

    #[test]
    fn never_overlaps_a_third_monitor() {
        let c = (3840, 0, 1920, 1080);
        // Dropping A just right of B would cover C: A goes to the far right instead
        // (or another free spot), never on top of C.
        let out = snap(&[A, B, c], 0, (1930, 0));
        let placed: Vec<Rect> = out
            .iter()
            .zip([A, B, c])
            .map(|(p, r)| (p.0, p.1, r.2, r.3))
            .collect();
        for i in 0..3 {
            for j in i + 1..3 {
                assert!(!overlaps(placed[i], placed[j]), "{placed:?}");
            }
        }
    }
}
