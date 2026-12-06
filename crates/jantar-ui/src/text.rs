//! Text measuring and drawing with cosmic-text into tiny-skia pixmaps.

use cosmic_text::{Attrs, Buffer, Color as TColor, Family, FontSystem, Metrics, Shaping, SwashCache};
use jantar_config::Color;
use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::Rect;

/// Font, size (physical pixels) and color of a piece of text.
#[derive(Debug, Clone, Copy)]
pub struct Style<'a> {
    pub font: &'a str,
    pub px: f32,
    pub color: Color,
}

/// Font database and glyph cache, shared by all widgets.
pub struct Text {
    fonts: FontSystem,
    cache: SwashCache,
}

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

fn family(name: &str) -> Family<'_> {
    match name {
        "sans-serif" | "sans" => Family::SansSerif,
        "serif" => Family::Serif,
        "monospace" | "mono" => Family::Monospace,
        other => Family::Name(other),
    }
}

/// Height of one text line for a font size of `px` pixels.
pub fn line_height(px: f32) -> u32 {
    (px * 1.25).ceil() as u32
}

impl Text {
    pub fn new() -> Self {
        Self {
            fonts: FontSystem::new(),
            cache: SwashCache::new(),
        }
    }

    fn buffer(&mut self, text: &str, font: &str, px: f32) -> Buffer {
        let mut buf = Buffer::new(&mut self.fonts, Metrics::new(px, line_height(px) as f32));
        buf.set_size(None, None);
        buf.set_text(text, &Attrs::new().family(family(font)), Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.fonts, false);
        buf
    }

    /// Size of a single-line text in physical pixels.
    pub fn measure(&mut self, text: &str, style: &Style) -> (u32, u32) {
        let buf = self.buffer(text, style.font, style.px);
        let (mut w, mut h) = (0.0f32, 0.0f32);
        for run in buf.layout_runs() {
            w = w.max(run.line_w);
            h += run.line_height;
        }
        (w.ceil() as u32, h.ceil() as u32)
    }

    /// `s` as it fits in `max_w` physical px: whole, or cut with "…" at the end (a binary
    /// search over the character boundaries: few measurements for long titles).
    pub fn ellipsize(&mut self, s: &str, style: &Style, max_w: u32) -> String {
        if self.measure(s, style).0 <= max_w {
            return s.to_string();
        }
        let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
        // The longest prefix (by character count `n`) whose "prefix…" fits.
        let (mut lo, mut hi) = (0usize, ends.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate = format!("{}…", s[..ends[mid.min(ends.len() - 1)]].trim_end());
            let fits = mid < ends.len() && self.measure(&candidate, style).0 <= max_w;
            if fits {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let end = ends.get(lo).copied().unwrap_or(0);
        format!("{}…", s[..end].trim_end())
    }

    /// `s` broken into lines of at most `max_w` physical px at spaces (a word longer than
    /// a line is cut with "…"), at most `max_lines`; the last line ends with "…" when text
    /// is left over. Line breaks in `s` are kept.
    pub fn wrap(&mut self, s: &str, style: &Style, max_w: u32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut rest = false;
        'paragraphs: for paragraph in s.lines() {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                let candidate = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if self.measure(&candidate, style).0 <= max_w {
                    line = candidate;
                    continue;
                }
                if !line.is_empty() {
                    if lines.len() + 1 == max_lines {
                        lines.push(line);
                        rest = true;
                        break 'paragraphs;
                    }
                    lines.push(std::mem::take(&mut line));
                }
                line = self.ellipsize(word, style, max_w);
            }
            if lines.len() == max_lines {
                rest = true;
                break;
            }
            lines.push(line);
        }
        if rest && let Some(last) = lines.last_mut() {
            let cut = format!("{} …", last.trim_end_matches('…'));
            *last = self.ellipsize(&cut, style, max_w);
        }
        // Empty paragraphs at the end are not lines.
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    /// Draw `text` with its top-left corner at (`x`, `y`); nothing is drawn outside `clip`
    /// (the widget's rectangle), so partial damage of that rectangle is always enough.
    pub fn draw(&mut self, pixmap: &mut Pixmap, text: &str, style: &Style, x: i32, y: i32, clip: Rect) {
        let mut buf = self.buffer(text, style.font, style.px);
        let color = style.color;
        let w = pixmap.width() as i32;
        let (x0, y0) = (clip.x as i32, clip.y as i32);
        let x1 = (x0 + clip.w as i32).min(w);
        let y1 = (y0 + clip.h as i32).min(pixmap.height() as i32);
        let pixels = pixmap.pixels_mut();
        let fg = TColor::rgba(color.r, color.g, color.b, color.a);
        buf.draw(&mut self.fonts, &mut self.cache, fg, |gx, gy, gw, gh, c| {
            let a = u32::from(c.a());
            if a == 0 {
                return;
            }
            for yy in (gy + y).max(y0)..(gy + y + gh as i32).min(y1) {
                for xx in (gx + x).max(x0)..(gx + x + gw as i32).min(x1) {
                    let p = &mut pixels[(yy * w + xx) as usize];
                    // Source-over onto a premultiplied destination.
                    let inv = 255 - a;
                    let mix = |s: u8, d: u8| ((u32::from(s) * a + u32::from(d) * inv) / 255) as u8;
                    let al = (a + u32::from(p.alpha()) * inv / 255) as u8;
                    let (r, g, b) = (mix(c.r(), p.red()), mix(c.g(), p.green()), mix(c.b(), p.blue()));
                    if let Some(px) = PremultipliedColorU8::from_rgba(r.min(al), g.min(al), b.min(al), al) {
                        *p = px;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_wraps_at_spaces_and_ends_with_an_ellipsis() {
        let mut text = Text::new();
        let style = Style {
            font: "sans-serif",
            px: 14.0,
            color: jantar_config::Color::rgb(0, 0, 0),
        };
        let (w, _) = text.measure("aaaa bbbb", &style);
        let lines = text.wrap("aaaa bbbb cccc dddd eeee ffff", &style, w, 2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "aaaa bbbb");
        assert!(lines[1].ends_with('…'), "{lines:?}");
        assert_eq!(text.wrap("one\ntwo", &style, 1000, 5), ["one", "two"]);
        assert_eq!(text.wrap("short", &style, 1000, 3), ["short"]);
    }
}
