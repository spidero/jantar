//! Boards of colored cells a plugin gives in its view (`cells = { ... }`): a picture for the
//! screensaver or a desktop tile. The plugin says what each cell is, the shell draws it.
//!
//! ```lua
//! return { cells = {
//!   width = 96, height = 54,           -- cells
//!   data = string.rep(".", 96 * 54),   -- one byte per cell, row by row
//!   colors = { a = "#f2b25c", b = "accent80" },   -- a byte without a color is empty
//!   gap = true,                        -- rounded cells with a gap; else they touch
//!   shade = false,                     -- not fainter close to the screensaver's panels
//! } }
//! ```

use jantar_config::Color;
use jantar_lua::mlua::{self, Table};
use jantar_ui::Rect;
use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::render;

/// At most this many cells on a board.
pub const MAX_CELLS: u32 = 40_000;
/// Rows a plugin may ask for (`rows` in its table), and those it gets without asking.
const ROWS: std::ops::RangeInclusive<u32> = 20..=180;
const DEFAULT_ROWS: u32 = 54;
/// Side of a cell in the picture, with and without gaps; the compositor enlarges it.
const GAP_PX: u32 = 10;
const FULL_PX: u32 = 4;
/// Changes are gathered in blocks of so many cells a side.
const BLOCK: usize = 6;
/// How much of its opacity a cell keeps close to a panel's text.
const SHADED: f32 = 0.35;

/// A cell's color: its own, or the theme's accent with an opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    Own(Color),
    Accent(u8),
}

impl Ink {
    /// "#rrggbb", "#rrggbbaa", "accent" or "accentaa".
    fn parse(s: &str) -> Option<Self> {
        match s.strip_prefix("accent") {
            Some("") => Some(Self::Accent(255)),
            Some(a) if a.len() == 2 => u8::from_str_radix(a, 16).ok().map(Self::Accent),
            Some(_) => None,
            None => Color::try_from(s.to_owned()).ok().map(Self::Own),
        }
    }

    fn color(self, accent: Color) -> Color {
        match self {
            Self::Own(c) => c,
            Self::Accent(a) => Color { a, ..accent },
        }
    }
}

/// A board as a plugin gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cells {
    pub width: u32,
    pub height: u32,
    data: Box<[u8]>,
    colors: Vec<(u8, Ink)>,
    gap: bool,
    /// Fainter close to the screensaver's panels (not for a picture that fills the board).
    shade: bool,
}

impl Cells {
    /// From the view's `cells` table.
    pub fn from_lua(t: &Table) -> mlua::Result<Self> {
        let bad = |what: String| mlua::Error::RuntimeError(format!("cells: {what}"));
        let (width, height): (u32, u32) = (t.get("width")?, t.get("height")?);
        if width == 0 || height == 0 || width.saturating_mul(height) > MAX_CELLS {
            return Err(bad(format!(
                "{width} x {height} cells, wanted 1 to {MAX_CELLS} in all"
            )));
        }
        let data: mlua::LuaString = t.get("data")?;
        let data: Box<[u8]> = Box::from(&*data.as_bytes());
        if data.len() != (width * height) as usize {
            return Err(bad(format!(
                "{} bytes of data for {width} x {height} cells",
                data.len()
            )));
        }
        let mut colors = Vec::new();
        for pair in t.get::<Table>("colors")?.pairs::<mlua::LuaString, String>() {
            let (key, color) = pair?;
            let &[byte] = &*key.as_bytes() else {
                return Err(bad("a color's key is one byte".into()));
            };
            let ink = Ink::parse(&color).ok_or_else(|| bad(format!("no color \"{color}\"")))?;
            colors.push((byte, ink));
        }
        // Lua's tables have no order: the same colors must compare equal.
        colors.sort_unstable_by_key(|(b, _)| *b);
        Ok(Self {
            width,
            height,
            data,
            colors,
            gap: t.get::<Option<bool>>("gap")?.unwrap_or(false),
            shade: t.get::<Option<bool>>("shade")?.unwrap_or(true),
        })
    }
}

/// The board for a surface `size` large (logical px) of a plugin that wants `rows` cells
/// along the shorter side: columns and rows. The cells are square but for the rounding.
pub fn grid(size: (u32, u32), rows: Option<u32>) -> (u32, u32) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let rows = rows.unwrap_or(DEFAULT_ROWS).clamp(*ROWS.start(), *ROWS.end());
    let mut cell = w.min(h) / rows as f32;
    loop {
        let (cols, rows) = ((w / cell).round().max(3.0), (h / cell).round().max(3.0));
        if cols * rows <= MAX_CELLS as f32 {
            return (cols as u32, rows as u32);
        }
        cell *= 1.03;
    }
}

/// A board's picture; only cells that changed are drawn again.
#[derive(Default)]
pub struct Picture {
    pm: Option<Pixmap>,
    /// What each cell shows: its byte and whether it is shaded, None when empty.
    drawn: Vec<Option<(u8, bool)>>,
    /// The cells' looks by (shaded, byte), for `colors`, `gap` and `accent`.
    sprites: Vec<Option<Pixmap>>,
    look: Option<Look>,
    /// Where the last update changed it (pixels of the picture).
    damage: Vec<Rect>,
}

/// What the sprites were drawn for.
#[derive(PartialEq)]
struct Look {
    colors: Vec<(u8, Ink)>,
    gap: bool,
    accent: Color,
}

impl Picture {
    /// Bring the picture up to date with `cells`; those `shade` names are drawn fainter.
    pub fn update(&mut self, cells: &Cells, shade: &[bool], accent: Color) -> Option<&Pixmap> {
        let side = if cells.gap { GAP_PX } else { FULL_PX };
        let size = (cells.width * side, cells.height * side);
        let look = Look {
            colors: cells.colors.clone(),
            gap: cells.gap,
            accent,
        };
        let same_size = self
            .pm
            .as_ref()
            .is_some_and(|pm| (pm.width(), pm.height()) == size);
        if !same_size || self.look.as_ref() != Some(&look) {
            self.pm = Some(Pixmap::new(size.0, size.1)?);
            self.drawn = vec![None; cells.data.len()];
            self.sprites = vec![None; 512];
            for (byte, ink) in &cells.colors {
                let color = ink.color(accent);
                let faint = Color {
                    a: (f32::from(color.a) * SHADED) as u8,
                    ..color
                };
                self.sprites[usize::from(*byte)] = Some(sprite(side, cells.gap, color)?);
                self.sprites[256 + usize::from(*byte)] = Some(sprite(side, cells.gap, faint)?);
            }
            self.look = Some(look);
        }
        let pm = self.pm.as_mut()?;
        let (side, width) = (side as usize, cells.width as usize);
        let across = width.div_ceil(BLOCK);
        let mut changed = vec![false; across * (cells.height as usize).div_ceil(BLOCK)];
        let stride = pm.width() as usize;
        let pixels = pm.pixels_mut();
        for (i, (drawn, byte)) in self.drawn.iter_mut().zip(cells.data.iter()).enumerate() {
            let shaded = cells.shade && shade.get(i).copied().unwrap_or(false);
            let sprite = self.sprites[usize::from(shaded) * 256 + usize::from(*byte)].as_ref();
            let now = sprite.map(|_| (*byte, shaded));
            if *drawn == now {
                continue;
            }
            *drawn = now;
            changed[i / width / BLOCK * across + i % width / BLOCK] = true;
            let corner = (i / width * stride + i % width) * side;
            for row in 0..side {
                let to = &mut pixels[corner + row * stride..][..side];
                match sprite {
                    Some(s) => to.copy_from_slice(&s.pixels()[row * side..][..side]),
                    None => to.fill(PremultipliedColorU8::TRANSPARENT),
                }
            }
        }
        // Neighbouring blocks of a row in one rectangle.
        self.damage.clear();
        for (row, blocks) in changed.chunks(across).enumerate() {
            let mut x = 0;
            for run in blocks.chunk_by(|a, b| a == b) {
                if run[0] {
                    let block = (BLOCK * side) as u32;
                    let (left, top) = (x as u32 * block, row as u32 * block);
                    self.damage.push(Rect {
                        x: left,
                        y: top,
                        w: (run.len() as u32 * block).min(size.0 - left),
                        h: block.min(size.1 - top),
                    });
                }
                x += run.len();
            }
        }
        self.pm.as_ref()
    }

    /// Where the last `update` changed the picture (nowhere: empty). The compositor then
    /// scales and blends only that, which without a graphics card is most of the work.
    pub fn damage(&self) -> &[Rect] {
        &self.damage
    }

    pub fn pixmap(&self) -> Option<&Pixmap> {
        self.pm.as_ref()
    }
}

/// One cell: a rounded square with a gap around it, or a full one.
fn sprite(side: u32, gap: bool, color: Color) -> Option<Pixmap> {
    let mut pm = Pixmap::new(side, side)?;
    if gap {
        let inner = side as f32 - 2.0;
        render::fill_rounded(&mut pm, 1.0, 1.0, inner, inner, 2.5, color);
    } else {
        pm.fill(tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a));
    }
    Some(pm)
}

/// The cells of a `grid` over a surface `size` large (logical px) that `pm` covers, drawn
/// at `pos` (logical px) with `scale` pixels per logical one.
pub fn covered(
    grid: (u32, u32),
    size: (u32, u32),
    pm: &Pixmap,
    pos: (i32, i32),
    scale: f32,
) -> Vec<(u32, u32)> {
    /// Mean opacity from which a cell counts (a text's shadow alone does not).
    const SOLID: u32 = 100;
    let cell = (
        size.0 as f32 / grid.0 as f32 * scale,
        size.1 as f32 / grid.1 as f32 * scale,
    );
    let (x0, y0) = (pos.0 as f32 * scale, pos.1 as f32 * scale);
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let range = |from: f32, len: f32, cell: f32, n: u32| {
        let first = (from / cell).floor().max(0.0) as u32;
        first..(((from + len) / cell).ceil().max(0.0) as u32).min(n)
    };
    let mut out = Vec::new();
    for cy in range(y0, h, cell.1, grid.1) {
        for cx in range(x0, w, cell.0, grid.0) {
            // The cell's pixels in the picture; those outside it are clear.
            let span = |c: u32, cell: f32, from: f32, max: u32| {
                let a = (c as f32 * cell - from).round().max(0.0) as u32;
                let b = ((c + 1) as f32 * cell - from).round().max(0.0) as u32;
                a.min(max)..b.min(max)
            };
            let (xs, ys) = (
                span(cx, cell.0, x0, pm.width()),
                span(cy, cell.1, y0, pm.height()),
            );
            let mut sum = 0;
            for y in ys {
                let row = (y * pm.width()) as usize;
                sum += pm.pixels()[row + xs.start as usize..row + xs.end as usize]
                    .iter()
                    .map(|p| u32::from(p.alpha()))
                    .sum::<u32>();
            }
            if sum as f32 >= SOLID as f32 * cell.0 * cell.1 {
                out.push((cx, cy));
            }
        }
    }
    out
}

/// Which cells of a `grid` lie close to the `covered` ones (drawn fainter, so that a
/// panel's text stands out).
pub fn around(grid: (u32, u32), covered: &[(u32, u32)]) -> Vec<bool> {
    let r = (grid.0.min(grid.1) / 45).max(1);
    let mut out = vec![false; (grid.0 * grid.1) as usize];
    for &(x, y) in covered {
        for y in y.saturating_sub(r)..=(y + r).min(grid.1 - 1) {
            let row = (y * grid.0) as usize;
            let (a, b) = (x.saturating_sub(r) as usize, (x + r).min(grid.0 - 1) as usize);
            out[row + a..=row + b].fill(true);
        }
    }
    out
}

/// The `covered` cells as a plugin gets them: one byte per cell, "1" or "0".
pub fn mask(grid: (u32, u32), covered: &[(u32, u32)]) -> Vec<u8> {
    let mut out = vec![b'0'; (grid.0 * grid.1) as usize];
    for (x, y) in covered {
        out[(y * grid.0 + x) as usize] = b'1';
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use jantar_lua::mlua::Lua;

    const ACCENT: Color = Color::rgb(10, 20, 200);

    fn cells(code: &str) -> mlua::Result<Cells> {
        Cells::from_lua(&Lua::new().load(code).eval::<Table>()?)
    }

    #[test]
    fn a_board_is_checked() {
        let ok = cells(
            r##"{ width = 3, height = 2, data = "a.b..a", colors = { a = "#ff0000", b = "accent80" } }"##,
        )
        .expect("cells");
        assert_eq!(
            ok.colors,
            [(b'a', Ink::Own(Color::rgb(255, 0, 0))), (b'b', Ink::Accent(0x80))]
        );
        for bad in [
            r##"{ width = 3, height = 2, data = "a.b..", colors = {} }"##,
            r##"{ width = 0, height = 2, data = "", colors = {} }"##,
            r##"{ width = 1000, height = 1000, data = "", colors = {} }"##,
            r##"{ width = 70000, height = 70000, data = "", colors = {} }"##,
            r##"{ width = 1, height = 1, data = "a", colors = { ab = "#ff0000" } }"##,
            r##"{ width = 1, height = 1, data = "a", colors = { a = "red" } }"##,
            r##"{ width = 1, height = 1, data = "a", colors = { a = "accentzz" } }"##,
            r##"{ width = 1, height = 1, data = "a" }"##,
        ] {
            assert!(cells(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_grid_has_square_cells_and_a_limit() {
        assert_eq!(grid((1920, 1080), None), (96, 54));
        assert_eq!(grid((1080, 1920), Some(54)), (54, 96));
        assert_eq!(grid((1920, 1080), Some(1)), (36, 20));
        for size in [(1366, 768), (5120, 1440), (800, 480), (1, 1), (10_000, 100)] {
            let (c, r) = grid(size, Some(500));
            assert!(c >= 3 && r >= 3 && c * r <= MAX_CELLS, "{size:?}: {c} x {r}");
        }
    }

    #[test]
    fn the_picture_follows_the_board() {
        let board = |data: &str| {
            cells(&format!(
                r##"{{ width = 3, height = 1, data = "{data}", colors = {{ a = "#ffffff", b = "accent" }} }}"##
            ))
            .expect("cells")
        };
        let at = |pm: &Pixmap, x: u32| {
            let p = pm.pixel(x * FULL_PX + 1, 1).expect("pixel").demultiply();
            (p.red(), p.green(), p.blue(), p.alpha())
        };
        let mut p = Picture::default();
        let pm = p.update(&board("a.b"), &[], ACCENT).expect("picture");
        assert_eq!((pm.width(), pm.height()), (12, 4));
        assert_eq!(at(pm, 0), (255, 255, 255, 255));
        assert_eq!(at(pm, 1).3, 0);
        assert_eq!(at(pm, 2), (10, 20, 200, 255));
        // A cell that went, one that came and one that is shaded.
        let pm = p
            .update(&board(".aa"), &[false, false, true], ACCENT)
            .expect("picture");
        assert_eq!((at(pm, 0).3, at(pm, 1).3, at(pm, 2).3), (0, 255, 89));
        // The same again: nothing to show.
        p.update(&board(".aa"), &[false, false, true], ACCENT);
        assert!(p.damage().is_empty());
        // Another accent draws all of it again.
        let pm = p
            .update(&board("..b"), &[], Color::rgb(1, 2, 3))
            .expect("picture");
        assert_eq!(at(pm, 2), (1, 2, 3, 255));
    }

    #[test]
    fn only_the_changed_part_is_damaged() {
        // 20 x 8 cells: blocks of 6, the last ones smaller.
        let board = |set: &[usize]| {
            let mut data = vec![b'.'; 160];
            for i in set {
                data[*i] = b'a';
            }
            cells(&format!(
                r##"{{ width = 20, height = 8, data = "{}", colors = {{ a = "#ffffff" }} }}"##,
                String::from_utf8(data).expect("text")
            ))
            .expect("cells")
        };
        let mut p = Picture::default();
        p.update(&board(&[]), &[], ACCENT);
        p.update(&board(&[0, 7, 159]), &[], ACCENT);
        let rect = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(p.damage(), [rect(0, 0, 48, 24), rect(72, 24, 8, 8)]);
    }

    #[test]
    fn panels_cover_cells() {
        // Its left half is solid; it stands at (20, 10) on a board of 10 px cells.
        let mut pm = Pixmap::new(40, 20).expect("pixmap");
        render::fill_rounded(&mut pm, 0.0, 0.0, 20.0, 20.0, 0.0, ACCENT);
        let c = covered((10, 5), (100, 50), &pm, (20, 10), 1.0);
        assert_eq!(c, [(2, 1), (3, 1), (2, 2), (3, 2)]);
        let m = mask((10, 5), &c);
        assert_eq!(&m[10..20], b"0011000000");
        let near = around((10, 5), &c);
        assert_eq!(near.iter().filter(|n| **n).count(), 4 * 4);
        // Half off the monitor.
        assert_eq!(covered((10, 5), (100, 50), &pm, (-10, -10), 1.0), [(0, 0)]);
    }
}
