//! Box-drawing and block characters drawn as shapes, not font glyphs: lines meet the
//! cell edges exactly, so frames (mc, htop, tmux) have no gaps between rows.

/// Line weight towards one edge: none, light, heavy, double.
const N: u8 = 0;
const L: u8 = 1;
const H: u8 = 2;
const D: u8 = 3;

/// U+2500..=U+257F: weights up, down, left, right; dashes as the 5th value (number of
/// dashes; 0 = solid). Diagonals (U+2571..2573) are left to the font.
#[rustfmt::skip]
const LINES: [[u8; 5]; 128] = [
    [N,N,L,L,0],[N,N,H,H,0],[L,L,N,N,0],[H,H,N,N,0],[N,N,L,L,3],[N,N,H,H,3],[L,L,N,N,3],[H,H,N,N,3], // 2500
    [N,N,L,L,4],[N,N,H,H,4],[L,L,N,N,4],[H,H,N,N,4],[N,L,N,L,0],[N,L,N,H,0],[N,H,N,L,0],[N,H,N,H,0], // 2508
    [N,L,L,N,0],[N,L,H,N,0],[N,H,L,N,0],[N,H,H,N,0],[L,N,N,L,0],[L,N,N,H,0],[H,N,N,L,0],[H,N,N,H,0], // 2510
    [L,N,L,N,0],[L,N,H,N,0],[H,N,L,N,0],[H,N,H,N,0],[L,L,N,L,0],[L,L,N,H,0],[H,L,N,L,0],[L,H,N,L,0], // 2518
    [H,H,N,L,0],[H,L,N,H,0],[L,H,N,H,0],[H,H,N,H,0],[L,L,L,N,0],[L,L,H,N,0],[H,L,L,N,0],[L,H,L,N,0], // 2520
    [H,H,L,N,0],[H,L,H,N,0],[L,H,H,N,0],[H,H,H,N,0],[N,L,L,L,0],[N,L,H,L,0],[N,L,L,H,0],[N,L,H,H,0], // 2528
    [N,H,L,L,0],[N,H,H,L,0],[N,H,L,H,0],[N,H,H,H,0],[L,N,L,L,0],[L,N,H,L,0],[L,N,L,H,0],[L,N,H,H,0], // 2530
    [H,N,L,L,0],[H,N,H,L,0],[H,N,L,H,0],[H,N,H,H,0],[L,L,L,L,0],[L,L,H,L,0],[L,L,L,H,0],[L,L,H,H,0], // 2538
    [H,L,L,L,0],[L,H,L,L,0],[H,H,L,L,0],[H,L,H,L,0],[H,L,L,H,0],[L,H,H,L,0],[L,H,L,H,0],[H,L,H,H,0], // 2540
    [L,H,H,H,0],[H,H,H,L,0],[H,H,L,H,0],[H,H,H,H,0],[N,N,L,L,2],[N,N,H,H,2],[L,L,N,N,2],[H,H,N,N,2], // 2548
    [N,N,D,D,0],[D,D,N,N,0],[N,L,N,D,0],[N,D,N,L,0],[N,D,N,D,0],[N,L,D,N,0],[N,D,L,N,0],[N,D,D,N,0], // 2550
    [L,N,N,D,0],[D,N,N,L,0],[D,N,N,D,0],[L,N,D,N,0],[D,N,L,N,0],[D,N,D,N,0],[L,L,N,D,0],[D,D,N,L,0], // 2558
    [D,D,N,D,0],[L,L,D,N,0],[D,D,L,N,0],[D,D,D,N,0],[N,L,D,D,0],[N,D,L,L,0],[N,D,D,D,0],[L,N,D,D,0], // 2560
    [D,N,L,L,0],[D,N,D,D,0],[L,L,D,D,0],[D,D,L,L,0],[D,D,D,D,0],[N,L,N,L,0],[N,L,L,N,0],[L,N,L,N,0], // 2568
    [L,N,N,L,0],[N,N,N,N,0],[N,N,N,N,0],[N,N,N,N,0],[N,N,L,N,0],[L,N,N,N,0],[N,N,N,L,0],[N,L,N,N,0], // 2570
    [N,N,H,N,0],[H,N,N,N,0],[N,N,N,H,0],[N,H,N,N,0],[N,N,L,H,0],[L,H,N,N,0],[N,N,H,L,0],[H,L,N,N,0], // 2578
];

/// Where shapes are drawn: rectangles of the foreground color with a coverage
/// (255 = solid; shades use less).
pub trait Canvas {
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, coverage: u8);
}

/// Draw `ch` into the cell at (`x`, `y`) of `w` × `h` pixels; false when it is not
/// a character drawn here (the font draws it).
pub fn draw(c: &mut impl Canvas, ch: char, x: i32, y: i32, w: i32, h: i32) -> bool {
    let code = ch as u32;
    match code {
        0x2500..=0x257F => {
            let [up, down, left, right, dashes] = LINES[(code - 0x2500) as usize];
            if up == N && down == N && left == N && right == N {
                return false;
            }
            lines(c, [up, down, left, right], dashes, x, y, w, h);
            true
        }
        0x2580..=0x259F => {
            block(c, code, x, y, w, h);
            true
        }
        _ => false,
    }
}

fn lines(c: &mut impl Canvas, [up, down, left, right]: [u8; 4], dashes: u8, x: i32, y: i32, w: i32, h: i32) {
    // Light line about 1/8 of the cell width, at least one pixel; heavy twice that.
    let light = (w / 8).max(1);
    let thick = |weight: u8| if weight == H { light * 2 } else { light };
    let (cx, cy) = (x + w / 2, y + h / 2);
    // The two lines of a double line sit this far from the center.
    let off = light + (light + 1) / 2;
    if dashes > 0 {
        let n = i32::from(dashes);
        if left != N {
            let t = thick(left);
            let seg = w / n;
            for i in 0..n {
                c.rect(x + i * seg, cy - t / 2, seg - seg / 3, t, 255);
            }
        } else {
            let t = thick(up);
            let seg = h / n;
            for i in 0..n {
                c.rect(cx - t / 2, y + i * seg, t, seg - seg / 3, 255);
            }
        }
        return;
    }
    // A line of thickness `t` at `at` covers [at - t/2, at - t/2 + t). An arm runs from
    // the cell edge to the perpendicular line it meets at `stop` (of thickness `pt`,
    // 0 = none: the arms meet at the center), covering that line but not past it.
    let span = |edge: i32, stop: i32, pt: i32, dir: i32| {
        if dir > 0 {
            (stop - pt / 2, edge)
        } else {
            (edge, stop - pt / 2 + pt)
        }
    };
    let p = |weight: u8| if weight == D { off } else { 0 };
    let tv = [up, down]
        .into_iter()
        .filter(|&v| v != N)
        .map(thick)
        .max()
        .unwrap_or(0);
    let th = [left, right]
        .into_iter()
        .filter(|&v| v != N)
        .map(thick)
        .max()
        .unwrap_or(0);
    let vertical_double = up == D || down == D;
    let horizontal_double = left == D || right == D;

    for (weight, edge, dir) in [(left, x, -1), (right, x + w, 1)] {
        match weight {
            N => {}
            D => {
                // The line on the side of a vertical arm turns into it at that arm's
                // near line; the other one at the far line (outer corner), or meets its
                // twin at the center when there is no vertical arm.
                for (side, here, other) in [(-1, up, down), (1, down, up)] {
                    let (stop, pt) = if here != N {
                        (cx + dir * p(here), thick(here))
                    } else if other != N {
                        (cx - dir * p(other), thick(other))
                    } else {
                        (cx, 0)
                    };
                    let (a, b) = span(edge, stop, pt, dir);
                    c.rect(a, cy + side * off - light / 2, b - a, light, 255);
                }
            }
            _ => {
                let t = thick(weight);
                // Stop at the near line of a double vertical, else cover the vertical line.
                let (stop, pt) = if vertical_double {
                    (cx + dir * off, light)
                } else {
                    (cx, tv)
                };
                let (a, b) = span(edge, stop, pt, dir);
                c.rect(a, cy - t / 2, b - a, t, 255);
            }
        }
    }
    for (weight, edge, dir) in [(up, y, -1), (down, y + h, 1)] {
        match weight {
            N => {}
            D => {
                for (side, here, other) in [(-1, left, right), (1, right, left)] {
                    let (stop, pt) = if here != N {
                        (cy + dir * p(here), thick(here))
                    } else if other != N {
                        (cy - dir * p(other), thick(other))
                    } else {
                        (cy, 0)
                    };
                    let (a, b) = span(edge, stop, pt, dir);
                    c.rect(cx + side * off - light / 2, a, light, b - a, 255);
                }
            }
            _ => {
                let t = thick(weight);
                let (stop, pt) = if horizontal_double {
                    (cy + dir * off, light)
                } else {
                    (cy, th)
                };
                let (a, b) = span(edge, stop, pt, dir);
                c.rect(cx - t / 2, a, t, b - a, 255);
            }
        }
    }
}

fn block(c: &mut impl Canvas, code: u32, x: i32, y: i32, w: i32, h: i32) {
    let eighth_h = |n: i32| (h * n + 4) / 8;
    let eighth_w = |n: i32| (w * n + 4) / 8;
    let (hw, hh) = (w / 2, h / 2);
    match code {
        0x2580 => c.rect(x, y, w, hh, 255),
        // Lower one to eight eighths.
        0x2581..=0x2588 => {
            let n = (code - 0x2580) as i32;
            let bh = eighth_h(n);
            c.rect(x, y + h - bh, w, bh, 255);
        }
        // Left seven to one eighths.
        0x2589..=0x258F => {
            let n = (0x2590 - code) as i32;
            c.rect(x, y, eighth_w(n), h, 255);
        }
        0x2590 => c.rect(x + hw, y, w - hw, h, 255),
        0x2591 => c.rect(x, y, w, h, 64),
        0x2592 => c.rect(x, y, w, h, 128),
        0x2593 => c.rect(x, y, w, h, 192),
        0x2594 => c.rect(x, y, w, eighth_h(1), 255),
        0x2595 => {
            let bw = eighth_w(1);
            c.rect(x + w - bw, y, bw, h, 255);
        }
        // Quadrants: bit 1 upper left, 2 upper right, 4 lower left, 8 lower right.
        _ => {
            let bits = match code {
                0x2596 => 4,
                0x2597 => 8,
                0x2598 => 1,
                0x2599 => 1 | 4 | 8,
                0x259A => 1 | 8,
                0x259B => 1 | 2 | 4,
                0x259C => 1 | 2 | 8,
                0x259D => 2,
                0x259E => 2 | 4,
                _ => 2 | 4 | 8, // 0x259F
            };
            if bits & 1 != 0 {
                c.rect(x, y, hw, hh, 255);
            }
            if bits & 2 != 0 {
                c.rect(x + hw, y, w - hw, hh, 255);
            }
            if bits & 4 != 0 {
                c.rect(x, y + hh, hw, h - hh, 255);
            }
            if bits & 8 != 0 {
                c.rect(x + hw, y + hh, w - hw, h - hh, 255);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records covered pixels of one 8×16 cell.
    struct Grid([[u8; 8]; 16]);

    impl Canvas for Grid {
        fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, coverage: u8) {
            for yy in y.max(0)..(y + h).min(16) {
                for xx in x.max(0)..(x + w).min(8) {
                    self.0[yy as usize][xx as usize] = coverage;
                }
            }
        }
    }

    fn cell(ch: char) -> Grid {
        let mut g = Grid([[0; 8]; 16]);
        assert!(draw(&mut g, ch, 0, 0, 8, 16), "{ch}");
        g
    }

    #[test]
    fn lines_reach_the_cell_edges() {
        // A vertical line touches the top and bottom rows: rows of frames join.
        let v = cell('│');
        assert!(v.0[0].iter().any(|&p| p > 0) && v.0[15].iter().any(|&p| p > 0));
        // A corner: down and right only.
        let c = cell('┌');
        assert!(c.0[0].iter().all(|&p| p == 0), "nothing above the corner");
        assert!(c.0[15].iter().any(|&p| p > 0));
        assert!(c.0.iter().any(|row| row[7] > 0), "reaches the right edge");
        assert!(c.0.iter().all(|row| row[0] == 0), "nothing on the left");
        // Full block and a shade.
        assert!(cell('█').0.iter().flatten().all(|&p| p == 255));
        assert!(cell('░').0.iter().flatten().all(|&p| p == 64));
        // The lower half.
        let lower = cell('▄');
        assert!(lower.0[0][0] == 0 && lower.0[15][0] == 255);
        // Not ours: letters and diagonals.
        let mut g = Grid([[0; 8]; 16]);
        assert!(!draw(&mut g, 'a', 0, 0, 8, 16));
        assert!(!draw(&mut g, '╱', 0, 0, 8, 16));
    }
}
