//! Drawing the terminal grid into a frame of premultiplied ARGB pixels.
//!
//! The frame is kept between draws: only rows the terminal reports as changed are
//! drawn again, and only they are copied to the compositor's buffer (surface damage).

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::RenderableCursor;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

use crate::boxdraw::{self, Canvas};
use crate::font::Font;
use crate::palette::Palette;

/// Premultiplied ARGB, as `wl_shm` Argb8888 expects in memory (little endian).
pub fn argb(c: Rgb, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let p = |v: u8| u32::from(v) * a / 255;
    (a << 24) | (p(c.r) << 16) | (p(c.g) << 8) | p(c.b)
}

/// Source-over of opaque `c` with coverage `cov` onto premultiplied `dst`.
fn blend(dst: u32, c: Rgb, cov: u32) -> u32 {
    if cov >= 255 {
        return argb(c, 255);
    }
    let inv = 255 - cov;
    let ch = |shift: u32, src: u8| ((u32::from(src) * cov + ((dst >> shift) & 0xff) * inv) / 255) << shift;
    let a = (cov + ((dst >> 24) & 0xff) * inv / 255) << 24;
    a | ch(16, c.r) | ch(8, c.g) | ch(0, c.b)
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize],
        }
    }

    fn fill(&mut self, x: i32, y: i32, w: u32, h: u32, color: u32) {
        let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
        let x1 = (x + w as i32).clamp(0, self.width as i32) as u32;
        let y1 = (y + h as i32).clamp(0, self.height as i32) as u32;
        if x0 >= x1 {
            return;
        }
        for row in y0..y1 {
            let start = (row * self.width) as usize;
            self.pixels[start + x0 as usize..start + x1 as usize].fill(color);
        }
    }
}

/// What does not come from the terminal itself.
pub struct Look<'a> {
    pub palette: &'a Palette,
    /// Background opacity 0..=255 (cells with the default background, and the border).
    pub alpha: u8,
    /// Space between the window edge and the grid, physical pixels.
    pub pad: u32,
    /// Height of the tab bar above (the grid starts at `top + pad`).
    pub top: u32,
    pub focused: bool,
    /// Blink phase: false hides a blinking cursor.
    pub cursor_on: bool,
    /// Our default shape, used when the program asks for none.
    pub scale: u32,
}

/// Grid size that fits `width` × `height` pixels.
pub fn grid_size(font: &Font, width: u32, height: u32, pad: u32) -> (usize, usize) {
    let cols = width.saturating_sub(2 * pad) / font.cell_w;
    let rows = height.saturating_sub(2 * pad) / font.cell_h;
    (cols.max(2) as usize, rows.max(1) as usize)
}

/// Draw the padding/border around the grid (after a resize or a scheme change).
pub fn draw_border(frame: &mut Frame, look: &Look) {
    let pal = look.palette;
    let color = argb(
        look.palette
            .border
            .unwrap_or(pal.get(NamedColor::Background as usize)),
        if pal.border.is_some() { 255 } else { look.alpha },
    );
    frame.pixels.fill(color);
}

/// Draw the viewport rows `rows`.
pub fn draw_rows<T: EventListener>(
    frame: &mut Frame,
    font: &mut Font,
    term: &Term<T>,
    look: &Look,
    rows: impl Iterator<Item = usize>,
) {
    let content = term.renderable_content();
    let (cursor, selection) = (content.cursor, content.selection);
    for row in rows {
        draw_row(frame, font, term, look, row, cursor, selection);
    }
}

fn draw_row<T: EventListener>(
    frame: &mut Frame,
    font: &mut Font,
    term: &Term<T>,
    look: &Look,
    row: usize,
    cursor: RenderableCursor,
    selection: Option<SelectionRange>,
) {
    let (cw, ch) = (font.cell_w, font.cell_h);
    let pad = look.pad as i32;
    let y = look.top as i32 + pad + (row as u32 * ch) as i32;
    let grid = term.grid();
    if row >= grid.screen_lines() {
        return;
    }
    let pal = look.palette;
    let overrides = term.colors();
    let offset = grid.display_offset() as i32;
    let line = Line(row as i32 - offset);
    let cols = grid.columns();
    let default_bg = pal.resolve(Color::Named(NamedColor::Background), overrides);
    let cursor_here = cursor.point.line == line && look.cursor_on;
    let line_width = cols as u32 * cw;
    frame.fill(pad, y, line_width, ch, argb(default_bg, look.alpha));

    for col in 0..cols {
        let cell = &grid[line][Column(col)];
        let x = pad + (col as u32 * cw) as i32;
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) {
            2 * cw
        } else {
            cw
        };
        let mut fg = pal.resolve(cell.fg, overrides);
        let mut bg_color = cell.bg;
        let mut bg = pal.resolve(cell.bg, overrides);
        if cell.flags.contains(Flags::DIM) {
            fg = dim(cell.fg, fg, pal, overrides);
        }
        let selected = selection.is_some_and(|s| s.contains(Point::new(line, Column(col))));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            bg_color = Color::Spec(bg);
        }
        if selected {
            // A soft accent behind selected text, the text keeps its color.
            bg = pal.selection;
            bg_color = Color::Spec(bg);
        }
        let block = cursor_here
            && cursor.point.column == Column(col)
            && look.focused
            && cursor.shape == CursorShape::Block;
        if block {
            bg = pal.resolve(Color::Named(NamedColor::Cursor), overrides);
            fg = default_bg;
            bg_color = Color::Spec(bg);
        }
        if bg_color != Color::Named(NamedColor::Background) {
            frame.fill(x, y, width, ch, argb(bg, 255));
            if !block {
                fg = pal.readable(fg, bg);
            }
        }
        let shape = !cell.flags.contains(Flags::HIDDEN)
            && boxdraw::draw(
                &mut Paint {
                    frame: &mut *frame,
                    color: fg,
                },
                cell.c,
                x,
                y,
                width as i32,
                ch as i32,
            );
        if !shape && !cell.flags.contains(Flags::HIDDEN) {
            let bold = cell.flags.contains(Flags::BOLD);
            let italic = cell.flags.contains(Flags::ITALIC);
            draw_glyph(frame, font, cell.c, bold, italic, x, y, fg, i32::MAX);
        }
        let thick = look.scale.max(1);
        if cell.flags.intersects(Flags::ALL_UNDERLINES) {
            let uy = y + font.baseline + thick as i32;
            frame.fill(
                x,
                uy.min(y + ch as i32 - thick as i32),
                width,
                thick,
                argb(fg, 255),
            );
            if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
                frame.fill(
                    x,
                    (uy + 2 * thick as i32).min(y + ch as i32 - thick as i32),
                    width,
                    thick,
                    argb(fg, 255),
                );
            }
        }
        if cell.flags.contains(Flags::STRIKEOUT) {
            frame.fill(
                x,
                y + font.baseline - (ch as i32) / 4,
                width,
                thick,
                argb(fg, 255),
            );
        }
        if cursor_here && cursor.point.column == Column(col) && !block {
            draw_cursor(
                frame,
                look,
                pal.resolve(Color::Named(NamedColor::Cursor), overrides),
                cursor.shape,
                x,
                y,
                width,
                ch,
            );
        }
    }
    if pal.scanlines {
        // Every other pixel row a little darker, like the lines of a phosphor monitor.
        for py in (y.max(0) as u32..(y as u32 + ch).min(frame.height)).filter(|py| py % 2 == 1) {
            // Cells may be wider than a tiny window: stay inside the row.
            let x0 = look.pad.min(frame.width);
            let x1 = (look.pad + line_width).min(frame.width);
            let row = (py * frame.width) as usize;
            for px in &mut frame.pixels[row + x0 as usize..row + x1 as usize] {
                *px = darken(*px);
            }
        }
    }
}

fn dim(color: Color, rgb: Rgb, pal: &Palette, overrides: &Colors) -> Rgb {
    match color {
        Color::Named(n) => pal.resolve(Color::Named(n.to_dim()), overrides),
        Color::Indexed(i) if i < 8 => pal.get(NamedColor::DimBlack as usize + usize::from(i)),
        _ => Rgb {
            r: (u16::from(rgb.r) * 2 / 3) as u8,
            g: (u16::from(rgb.g) * 2 / 3) as u8,
            b: (u16::from(rgb.b) * 2 / 3) as u8,
        },
    }
}

/// Shapes of box-drawing characters in the cell's text color.
struct Paint<'a> {
    frame: &'a mut Frame,
    color: Rgb,
}

impl Canvas for Paint<'_> {
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, coverage: u8) {
        if w <= 0 || h <= 0 {
            return;
        }
        if coverage == 255 {
            self.frame.fill(x, y, w as u32, h as u32, argb(self.color, 255));
            return;
        }
        let (fw, fh) = (self.frame.width as i32, self.frame.height as i32);
        for py in y.max(0)..(y + h).min(fh) {
            for px in x.max(0)..(x + w).min(fw) {
                let p = &mut self.frame.pixels[(py * fw + px) as usize];
                *p = blend(*p, self.color, u32::from(coverage));
            }
        }
    }
}

/// The visual bell: a light veil of `c` over the whole frame.
pub fn flash(frame: &mut Frame, c: Rgb) {
    for px in &mut frame.pixels {
        *px = blend(*px, c, 40);
    }
}

/// Source-over of premultiplied `src` with coverage `cov` (0..=255) onto `dst`.
fn over(dst: u32, src: u32, cov: u32) -> u32 {
    let ch = |shift: u32| {
        let s = ((src >> shift) & 0xff) * cov / 255;
        let d = (dst >> shift) & 0xff;
        (s + d * (255 - ((src >> 24) & 0xff) * cov / 255) / 255).min(255) << shift
    };
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// A rectangle of `c` at opacity `alpha`, replacing what was there.
pub fn fill(frame: &mut Frame, x: i32, y: i32, w: u32, h: u32, c: Rgb, alpha: u8) {
    frame.fill(x, y, w, h, argb(c, alpha));
}

/// A rectangle with rounded top corners of radius `r` (anti-aliased), replacing what was
/// there except outside the corners, where it is drawn over.
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_top(frame: &mut Frame, x: i32, y: i32, w: u32, h: u32, r: u32, c: Rgb, alpha: u8) {
    let src = argb(c, alpha);
    let r = r.min(w / 2).min(h);
    frame.fill(x, y + r as i32, w, h - r, src);
    let (fw, fh) = (frame.width as i32, frame.height as i32);
    let rf = r as f32;
    for dy in 0..r as i32 {
        let py = y + dy;
        if py < 0 || py >= fh {
            continue;
        }
        for dx in 0..w as i32 {
            let px = x + dx;
            if px < 0 || px >= fw {
                continue;
            }
            // Distance from the corner circle's center, if in a corner.
            let cx = if dx < r as i32 {
                rf - dx as f32 - 0.5
            } else if dx >= w as i32 - r as i32 {
                dx as f32 + 0.5 - (w as f32 - rf)
            } else {
                0.0
            };
            let cy = rf - dy as f32 - 0.5;
            let cov = if cx <= 0.0 {
                1.0
            } else {
                (rf - (cx * cx + cy * cy).sqrt() + 0.5).clamp(0.0, 1.0)
            };
            let p = &mut frame.pixels[(py * fw + px) as usize];
            if cov >= 1.0 {
                *p = src;
            } else if cov > 0.0 {
                *p = over(*p, src, (cov * 255.0) as u32);
            }
        }
    }
}

/// `text` in one line from (`x`, `y`) (top of a cell row), cut with "…" so it ends
/// before `max_x`.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    frame: &mut Frame,
    font: &mut Font,
    text: &str,
    x: i32,
    y: i32,
    max_x: i32,
    c: Rgb,
    bold: bool,
) {
    let cw = font.cell_w as i32;
    let fits = ((max_x - x) / cw).max(0) as usize;
    let count = text.chars().count();
    let mut cx = x;
    for (i, ch) in text.chars().enumerate() {
        if count > fits && i + 1 == fits {
            draw_glyph(frame, font, '…', bold, false, cx, y, c, max_x);
            break;
        }
        if i >= fits {
            break;
        }
        draw_glyph(frame, font, ch, bold, false, cx, y, c, max_x);
        cx += cw;
    }
}

fn darken(px: u32) -> u32 {
    let a = px & 0xff00_0000;
    let c = |shift: u32| (((px >> shift) & 0xff) * 13 / 16) << shift;
    a | c(16) | c(8) | c(0)
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    frame: &mut Frame,
    font: &mut Font,
    ch: char,
    bold: bool,
    italic: bool,
    x: i32,
    y: i32,
    fg: Rgb,
    clip: i32,
) {
    let Some(glyph) = font.glyph(ch, bold, italic) else {
        return;
    };
    let (fw, fh) = (frame.width as i32, frame.height as i32);
    let fw_clip = fw.min(clip);
    for gy in 0..glyph.height as i32 {
        let py = y + glyph.top + gy;
        if py < 0 || py >= fh {
            continue;
        }
        for gx in 0..glyph.width as i32 {
            let px = x + glyph.left + gx;
            if px < 0 || px >= fw_clip {
                continue;
            }
            let i = (gy * glyph.width as i32 + gx) as usize;
            let dst = &mut frame.pixels[(py * fw + px) as usize];
            if glyph.color {
                let s = &glyph.data[i * 4..i * 4 + 4];
                let cov = u32::from(s[3]);
                if cov > 0 {
                    *dst = blend(
                        *dst,
                        Rgb {
                            r: s[0],
                            g: s[1],
                            b: s[2],
                        },
                        cov,
                    );
                }
            } else {
                let cov = u32::from(glyph.data[i]);
                if cov > 0 {
                    *dst = blend(*dst, fg, cov);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor(
    frame: &mut Frame,
    look: &Look,
    color: Rgb,
    shape: CursorShape,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
) {
    let c = argb(color, 255);
    let t = look.scale.max(1) * 2;
    match shape {
        CursorShape::Beam => frame.fill(x, y, t, h, c),
        CursorShape::Underline => frame.fill(x, y + h as i32 - t as i32, w, t, c),
        // Unfocused (or asked for): an outline.
        CursorShape::Block | CursorShape::HollowBlock => {
            let t = look.scale.max(1);
            frame.fill(x, y, w, t, c);
            frame.fill(x, y + h as i32 - t as i32, w, t, c);
            frame.fill(x, y, t, h, c);
            frame.fill(x + w as i32 - t as i32, y, t, h, c);
        }
        CursorShape::Hidden => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_premultiplied_and_blended() {
        let white = Rgb {
            r: 255,
            g: 255,
            b: 255,
        };
        assert_eq!(argb(white, 255), 0xffff_ffff);
        assert_eq!(argb(white, 0), 0);
        assert_eq!(argb(white, 128), 0x8080_8080);
        // Full coverage replaces, none keeps.
        assert_eq!(blend(0x8000_0000, white, 255), 0xffff_ffff);
        assert_eq!(blend(0x8010_2030, white, 0), 0x8010_2030);
        // Half white over transparent: half-opaque white (premultiplied).
        let half = blend(0, white, 128);
        assert_eq!(half >> 24, 128);
        assert_eq!((half >> 16) & 0xff, 128);
    }
}
