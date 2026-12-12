//! `[wallpaper.gradient]`: a wallpaper drawn from a few colors, with smooth transitions.
//!
//! Colors blend in OKLab (so a blue-to-orange gradient does not pass through grey mud) and
//! every pixel is dithered, so the long, slow transitions of a full screen show no bands.

use serde::Deserialize;

use crate::{Bounded, Color};

/// The most colors a gradient takes.
pub const MAX_GRADIENT_COLORS: usize = 8;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Gradient {
    /// 2–8 colors, spread evenly from start to end.
    pub colors: GradientColors,
    pub kind: GradientKind,
    /// Direction of a linear gradient in degrees, as in CSS: 0 = upwards, 90 = to the
    /// right, 180 = downwards.
    pub angle: Bounded<0, 359>,
}

impl Default for Gradient {
    fn default() -> Self {
        let (colors, angle) = GRADIENT_PRESETS[0];
        Self {
            colors: GradientColors::preset(colors),
            kind: GradientKind::Linear,
            angle: Bounded::new(angle),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientKind {
    /// Along a straight line at `angle`.
    #[default]
    Linear,
    /// From the middle of the screen out to its corners.
    Radial,
}

impl GradientKind {
    /// The name used in `jantar.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Radial => "radial",
        }
    }
}

/// The colors of a gradient: 2 to [`MAX_GRADIENT_COLORS`] of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<Color>")]
pub struct GradientColors(Vec<Color>);

impl GradientColors {
    /// Colors of a built-in preset (always valid hex).
    fn preset(hex: &[&str]) -> Self {
        Self(
            hex.iter()
                .filter_map(|h| Color::try_from((*h).to_string()).ok())
                .collect(),
        )
    }

    pub fn as_slice(&self) -> &[Color] {
        &self.0
    }
}

impl TryFrom<Vec<Color>> for GradientColors {
    type Error = String;

    fn try_from(colors: Vec<Color>) -> Result<Self, String> {
        if (2..=MAX_GRADIENT_COLORS).contains(&colors.len()) {
            Ok(Self(colors))
        } else {
            Err(format!(
                "a gradient takes 2 to {MAX_GRADIENT_COLORS} colors, not {}",
                colors.len()
            ))
        }
    }
}

/// Ready-made gradients for the settings: colors and the angle of a linear gradient.
/// The first is the default.
pub const GRADIENT_PRESETS: &[(&[&str], u32)] = &[
    // Amber dusk.
    (&["#1f1a2e", "#5a2a3c", "#c0622f", "#f2b25c"], 160),
    // Baltic: deep sea to a pale shore.
    (&["#0b1d33", "#1d4e6e", "#5d9aa6", "#d8e6dc"], 180),
    // Forest.
    (&["#0f2016", "#24472d", "#6c8a4a"], 135),
    // Northern lights.
    (&["#07131f", "#123a4a", "#1f8a70", "#9ad17a"], 200),
    // Lavender morning.
    (&["#3b3561", "#8c6fa8", "#e6a5b8", "#f8dccb"], 150),
    // Graphite.
    (&["#16181d", "#2c3038", "#4a505c"], 180),
    // Sunrise over the sea.
    (&["#1c2a4a", "#4f6fa0", "#f0a36b", "#fde2b0"], 0),
    // Mint.
    (&["#d9f2e6", "#9fd8c4", "#4e9a8f"], 120),
];

/// Steps of the color table: finer than 8-bit color, so the dither does the rest.
const STEPS: usize = 1024;

/// A gradient prepared for drawing at one size: colors are looked up per pixel, never
/// recomputed.
pub struct GradientPainter {
    /// Linear sRGB → 0..255 floats for `t` = 0..1, in `STEPS` steps.
    table: Vec<[f32; 3]>,
    kind: GradientKind,
    size: (f32, f32),
    /// Linear: unit direction, divided by the gradient line's length.
    dir: (f32, f32),
}

impl GradientPainter {
    pub fn new(g: &Gradient, width: u32, height: u32) -> Self {
        let lab: Vec<[f32; 3]> = g.colors.0.iter().map(|&c| oklab(c)).collect();
        let segments = (lab.len() - 1) as f32;
        let table = (0..STEPS)
            .map(|i| {
                let t = i as f32 / (STEPS - 1) as f32 * segments;
                let k = (t.floor() as usize).min(lab.len() - 2);
                let f = t - k as f32;
                let (a, b) = (lab[k], lab[k + 1]);
                let mixed = [0, 1, 2].map(|j| a[j] + (b[j] - a[j]) * f);
                srgb(mixed)
            })
            .collect();
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let rad = (g.angle.get() as f32).to_radians();
        // y grows downwards: 0° points up.
        let (dx, dy) = (rad.sin(), -rad.cos());
        // As in CSS: the line is long enough for the corners to get the end colors.
        let len = (w * dx).abs() + (h * dy).abs();
        Self {
            table,
            kind: g.kind,
            size: (w, h),
            dir: (dx / len, dy / len),
        }
    }

    /// Position along the gradient (0..1) of the pixel centre at `x`, `y`.
    fn t(&self, x: f32, y: f32) -> f32 {
        let (w, h) = self.size;
        let (px, py) = (x + 0.5 - w / 2.0, y + 0.5 - h / 2.0);
        match self.kind {
            GradientKind::Linear => px * self.dir.0 + py * self.dir.1 + 0.5,
            GradientKind::Radial => (px * px + py * py).sqrt() / (w * w + h * h).sqrt() * 2.0,
        }
    }

    /// Fill row `y` with pixels in the given byte order (`bgrx` = Wayland `Xrgb8888` in
    /// memory, otherwise RGB triples).
    pub fn row(&self, y: u32, out: &mut [u8], bgrx: bool) {
        let n = if bgrx { 4 } else { 3 };
        for (x, px) in out.chunks_exact_mut(n).enumerate() {
            let t = self.t(x as f32, y as f32).clamp(0.0, 1.0);
            let c = self.table[(t * (STEPS - 1) as f32).round() as usize];
            let d = BAYER[(y as usize & 3) * 4 + (x & 3)];
            let [r, g, b] = c.map(|v| (v + d).clamp(0.0, 255.0) as u8);
            if bgrx {
                px.copy_from_slice(&[b, g, r, 0xff]);
            } else {
                px.copy_from_slice(&[r, g, b]);
            }
        }
    }
}

/// Ordered dither, 4×4, in 0..1: added before truncating to 8 bits.
const BAYER: [f32; 16] = {
    let m = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut out = [0.0; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = (m[i] as f32 + 0.5) / 16.0;
        i += 1;
    }
    out
};

fn to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    s * 255.0
}

/// sRGB color → OKLab.
fn oklab(c: Color) -> [f32; 3] {
    let (r, g, b) = (to_linear(c.r), to_linear(c.g), to_linear(c.b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// OKLab → sRGB as 0..255 floats.
fn srgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        from_linear(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_),
        from_linear(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_),
        from_linear(-0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two(a: &str, b: &str, kind: GradientKind, angle: u32) -> Gradient {
        Gradient {
            colors: GradientColors::preset(&[a, b]),
            kind,
            angle: Bounded::new(angle),
        }
    }

    fn pixel(p: &GradientPainter, x: u32, y: u32, w: u32) -> [u8; 3] {
        let mut row = vec![0; w as usize * 3];
        p.row(y, &mut row, false);
        let i = x as usize * 3;
        [row[i], row[i + 1], row[i + 2]]
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 2)
    }

    #[test]
    fn colors_round_trip_through_oklab() {
        for c in ["#000000", "#ffffff", "#c0622f", "#1d4e6e"] {
            let c = Color::try_from(c.to_string()).unwrap_or(Color::rgb(0, 0, 0));
            let back = srgb(oklab(c)).map(|v| v.round() as u8);
            assert!(near(back, [c.r, c.g, c.b]), "{c}: {back:?}");
        }
    }

    #[test]
    fn a_downward_gradient_runs_from_top_to_bottom() {
        let g = two("#000000", "#ffffff", GradientKind::Linear, 180);
        let p = GradientPainter::new(&g, 100, 50);
        // Pixel centres sit half a pixel inside the ends.
        assert!(pixel(&p, 50, 0, 100).iter().all(|&v| v < 8));
        assert!(pixel(&p, 50, 49, 100).iter().all(|&v| v > 245));
        // Same row, same color (left to right does not change).
        assert!(pixel(&p, 0, 25, 100)[0].abs_diff(pixel(&p, 99, 25, 100)[0]) <= 1);
    }

    #[test]
    fn a_radial_gradient_starts_in_the_middle() {
        let g = two("#ff0000", "#0000ff", GradientKind::Radial, 0);
        let p = GradientPainter::new(&g, 101, 101);
        assert!(near(pixel(&p, 50, 50, 101), [255, 0, 0]));
        assert!(pixel(&p, 0, 0, 101)[2] > 240);
    }

    #[test]
    fn presets_are_valid() {
        for (colors, angle) in GRADIENT_PRESETS {
            assert_eq!(GradientColors::preset(colors).0.len(), colors.len());
            assert!(GradientColors::try_from(GradientColors::preset(colors).0).is_ok());
            assert!(*angle < 360);
        }
    }

    #[test]
    fn color_count_is_checked() {
        assert!(GradientColors::try_from(vec![Color::rgb(0, 0, 0)]).is_err());
        assert!(GradientColors::try_from(vec![Color::rgb(0, 0, 0); 9]).is_err());
    }
}
