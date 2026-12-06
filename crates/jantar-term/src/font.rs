//! The terminal font: cell size and a cache of rasterized glyphs.
//!
//! Every character is shaped and rasterized once per style (regular, bold, italic) at
//! a whole-pixel position, then copied into the cells that show it. Characters missing
//! from the font come from fallback fonts (cosmic-text picks them).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight, Wrap,
};

/// Bitmaps kept at most; a terminal shows a few hundred different characters, more only
/// with CJK text, which then starts over.
const MAX_GLYPHS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    ch: char,
    bold: bool,
    italic: bool,
}

/// A rasterized glyph, placed relative to the top-left corner of its cell.
pub struct Glyph {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// One alpha byte per pixel (`color == false`) or RGBA (color emoji).
    pub data: Vec<u8>,
    pub color: bool,
}

/// The font database and rasterizer, shared by the fonts of all windows (loading the
/// system's fonts is the expensive part).
#[derive(Clone)]
pub struct Shaper(Rc<RefCell<(FontSystem, SwashCache)>>);

impl Shaper {
    pub fn new() -> Self {
        Self(Rc::new(RefCell::new((FontSystem::new(), SwashCache::new()))))
    }
}

pub struct Font {
    shaper: Shaper,
    family: String,
    metrics: Metrics,
    /// Cell size in physical pixels.
    pub cell_w: u32,
    pub cell_h: u32,
    /// Baseline from the top of a cell.
    pub baseline: i32,
    glyphs: HashMap<Key, Option<Glyph>>,
}

impl Font {
    /// `family` "monospace" is the system's monospace font; `px` is the size in physical
    /// pixels (logical size × scale).
    pub fn new(shaper: Shaper, family: &str, px: f32) -> Self {
        let mut font = Self {
            shaper,
            family: family.to_string(),
            metrics: Metrics::new(px, px),
            cell_w: 1,
            cell_h: 1,
            baseline: 0,
            glyphs: HashMap::new(),
        };
        font.set_size(px);
        font
    }

    /// The size in physical pixels.
    pub fn px(&self) -> f32 {
        self.metrics.font_size
    }

    /// New size (zoom, scale change): cell size measured again, glyphs rasterized again.
    pub fn set_size(&mut self, px: f32) {
        let px = px.max(4.0);
        self.metrics = Metrics::new(px, (px * 1.2).ceil());
        self.glyphs.clear();
        // The cell is as wide as the font's advance (measured on a run of characters, so
        // the rounding of one advance does not decide it) and as high as a line.
        let sample = "MMMMMMMMMM";
        let buffer = self.shape(sample, false, false);
        let width = buffer.layout_runs().map(|run| run.line_w).fold(0.0, f32::max);
        self.cell_w = ((width / sample.len() as f32).round() as u32).max(1);
        self.cell_h = (self.metrics.line_height as u32).max(1);
        self.baseline = buffer
            .layout_runs()
            .next()
            .map_or(self.cell_h as i32 * 4 / 5, |r| r.line_y.round() as i32);
    }

    fn shape(&mut self, text: &str, bold: bool, italic: bool) -> Buffer {
        let mut shaper = self.shaper.0.borrow_mut();
        let system = &mut shaper.0;
        let mut buffer = Buffer::new(system, self.metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        let family = if self.family.is_empty() || self.family == "monospace" {
            Family::Monospace
        } else {
            Family::Name(&self.family)
        };
        let mut attrs = Attrs::new().family(family);
        if bold {
            attrs = attrs.weight(Weight::BOLD);
        }
        if italic {
            attrs = attrs.style(Style::Italic);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(system, false);
        buffer
    }

    /// The bitmap of `ch`; None for blanks and characters no font has.
    pub fn glyph(&mut self, ch: char, bold: bool, italic: bool) -> Option<&Glyph> {
        let key = Key { ch, bold, italic };
        if !self.glyphs.contains_key(&key) {
            if self.glyphs.len() >= MAX_GLYPHS {
                self.glyphs.clear();
            }
            let glyph = self.rasterize(key);
            self.glyphs.insert(key, glyph);
        }
        self.glyphs.get(&key).and_then(Option::as_ref)
    }

    fn rasterize(&mut self, key: Key) -> Option<Glyph> {
        if key.ch == ' ' || key.ch.is_control() {
            return None;
        }
        let mut text = [0u8; 4];
        let buffer = self.shape(key.ch.encode_utf8(&mut text), key.bold, key.italic);
        let run = buffer.layout_runs().next()?;
        let baseline = run.line_y.round() as i32;
        let layout = run.glyphs.first()?;
        let physical = layout.physical((0.0, 0.0), 1.0);
        let image = {
            let mut shaper = self.shaper.0.borrow_mut();
            let (system, swash) = &mut *shaper;
            swash.get_image_uncached(system, physical.cache_key)?
        };
        let p = image.placement;
        if p.width == 0 || p.height == 0 {
            return None;
        }
        let color = match image.content {
            SwashContent::Mask => false,
            SwashContent::Color => true,
            // Not produced without subpixel rendering; treat as plain coverage.
            SwashContent::SubpixelMask => {
                let data = image.data.as_chunks::<4>().0.iter().map(|c| c[1]).collect();
                return Some(Glyph {
                    left: physical.x + p.left,
                    top: baseline + physical.y - p.top,
                    width: p.width,
                    height: p.height,
                    data,
                    color: false,
                });
            }
        };
        Some(Glyph {
            left: physical.x + p.left,
            top: baseline + physical.y - p.top,
            width: p.width,
            height: p.height,
            data: image.data,
            color,
        })
    }
}
