//! An accent color taken from a picture: the most common strong hue, made bright enough
//! to stand out on the panel.

use jantar_config::Color;

/// Hue buckets (15° each).
const BUCKETS: usize = 24;

/// The accent for RGBA pixels (straight alpha); None when the picture has no color
/// (grey, black or white only).
pub fn from_pixels(rgba: &[u8]) -> Option<Color> {
    // Per bucket: weight and the weighted sum of r, g, b.
    let mut sums = [[0f64; 4]; BUCKETS];
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < 128 {
            continue;
        }
        let (r, g, b) = (f64::from(px[0]), f64::from(px[1]), f64::from(px[2]));
        let (h, s, v) = hsv(r / 255.0, g / 255.0, b / 255.0);
        // Greys and near-black pixels say nothing about the picture's color.
        if s < 0.25 || v < 0.2 {
            continue;
        }
        let weight = s * v;
        let bucket = ((h / 360.0 * BUCKETS as f64) as usize).min(BUCKETS - 1);
        let sum = &mut sums[bucket];
        sum[0] += weight;
        sum[1] += r * weight;
        sum[2] += g * weight;
        sum[3] += b * weight;
    }
    // A bucket counts together with its neighbours (circularly: 355° and 5° are both
    // red), so a hue on a bucket edge is not split in two.
    let around = |i: usize| [(i + BUCKETS - 1) % BUCKETS, i, (i + 1) % BUCKETS];
    let best = (0..BUCKETS)
        .map(|i| {
            around(i).iter().fold([0f64; 4], |mut acc, &j| {
                for (a, s) in acc.iter_mut().zip(sums[j]) {
                    *a += s;
                }
                acc
            })
        })
        .max_by(|a, b| a[0].total_cmp(&b[0]))?;
    if best[0] <= 0.0 {
        return None;
    }
    let (r, g, b) = (best[1] / best[0], best[2] / best[0], best[3] / best[0]);
    let (h, s, v) = hsv(r / 255.0, g / 255.0, b / 255.0);
    // Strong and bright enough to read as an accent on dark and light backgrounds.
    let (r, g, b) = rgb(h, s.max(0.55), v.clamp(0.75, 0.95));
    let byte = |c: f64| (c * 255.0).round().clamp(0.0, 255.0) as u8;
    Some(Color::rgb(byte(r), byte(g), byte(b)))
}

/// Hue in degrees, saturation and value in 0..=1.
fn hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(colors: &[([u8; 3], usize)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (c, n) in colors {
            for _ in 0..*n {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        out
    }

    #[test]
    fn the_main_hue_wins_and_greys_do_not_count() {
        // Mostly grey, then blue sky, a little red.
        let px = picture(&[([128, 128, 128], 1000), ([40, 90, 200], 300), ([200, 30, 30], 50)]);
        let c = from_pixels(&px).expect("a color");
        assert!(c.b > c.r && c.b > c.g, "{c}");
        // Bright enough for an accent.
        assert!(c.b >= 190, "{c}");
        assert_eq!(
            from_pixels(&picture(&[([10, 10, 10], 50), ([240, 240, 240], 50)])),
            None
        );
        assert_eq!(from_pixels(&[]), None);
    }

    #[test]
    fn reds_on_both_sides_of_zero_degrees_are_one_hue() {
        // 40 % red at 355°, 40 % at 5°, 30 % blue: red is the main color.
        let px = picture(&[([220, 20, 37], 400), ([220, 37, 20], 400), ([30, 90, 220], 300)]);
        let c = from_pixels(&px).expect("a color");
        assert!(c.r > c.b && c.r > c.g, "{c}");
    }
}
