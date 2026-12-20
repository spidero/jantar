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

    /// Break `s` into at most `max_lines` lines of at most `max_w` pixels: by words, a
    /// word too long cut by characters (file names), paragraphs (`\n`) kept; the last
    /// line ends with "…" when text is left over.
    pub fn wrap(&mut self, s: &str, style: &Style, max_w: u32, max_lines: usize) -> Vec<String> {
        // Every measurement shapes the text it is given, so a huge body (a log dump in a
        // notification) is first cut to what `max_lines` lines could ever show: no glyph is
        // narrower than a quarter of the font size in practice.
        let budget = max_lines.saturating_mul(max_w as usize / (style.px / 4.0).max(1.0) as usize + 1);
        let s = s.trim();
        let cut_at = s.char_indices().nth(budget).map(|(i, _)| i);
        let s = cut_at.map_or(s, |i| &s[..i]);
        let mut lines = self.wrap_bounded(s, style, max_w, max_lines);
        if cut_at.is_some()
            && let Some(last) = lines.last_mut()
            && !last.ends_with('…')
        {
            *last = self.ellipsize_rest(&last.clone(), style, max_w);
        }
        lines
    }

    fn wrap_bounded(&mut self, s: &str, style: &Style, max_w: u32, max_lines: usize) -> Vec<String> {
        let paragraphs: Vec<&str> = s.lines().map(str::trim).collect();
        let mut lines: Vec<String> = Vec::new();
        for (n, paragraph) in paragraphs.iter().enumerate() {
            let mut rest = *paragraph;
            if rest.is_empty() {
                // An empty line never takes the last place (text may follow it).
                if lines.len() + 1 < max_lines {
                    lines.push(String::new());
                }
                continue;
            }
            if lines.len() >= max_lines {
                // Out of lines with text left: the last one shows it.
                if let Some(last) = lines.last_mut() {
                    *last = self.ellipsize_rest(&last.clone(), style, max_w);
                }
                return lines;
            }
            while !rest.is_empty() {
                let last = lines.len() + 1 >= max_lines;
                let more = paragraphs[n + 1..].iter().any(|p| !p.is_empty());
                if self.measure(rest, style).0 <= max_w && !(last && more) {
                    lines.push(rest.to_string());
                    break;
                }
                if last {
                    lines.push(self.ellipsize_rest(rest, style, max_w));
                    return lines;
                }
                // The longest run of whole words that fits; else as many characters as fit.
                let mut cut = None;
                for (i, _) in rest.char_indices().filter(|&(_, c)| breaks(c)) {
                    if self.measure(&rest[..i], style).0 <= max_w {
                        cut = Some(i);
                    } else {
                        break;
                    }
                }
                let cut = cut.unwrap_or_else(|| {
                    let mut end = 0;
                    for (i, c) in rest.char_indices() {
                        if self.measure(&rest[..i + c.len_utf8()], style).0 > max_w {
                            break;
                        }
                        end = i + c.len_utf8();
                    }
                    end.max(rest.chars().next().map_or(0, char::len_utf8))
                });
                lines.push(rest[..cut].trim_end().to_string());
                rest = rest[cut..].trim_start();
            }
        }
        // Empty paragraphs at the end are not lines.
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    /// `s` ended with "…" in `max_w` (text that is left over: always cut, even when it
    /// would fit).
    fn ellipsize_rest(&mut self, s: &str, style: &Style, max_w: u32) -> String {
        let cut = self.ellipsize(s, style, max_w);
        if cut.ends_with('…') {
            cut
        } else {
            self.ellipsize(&format!("{}…", s.trim_end()), style, max_w)
        }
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
        // cosmic-text hands over the glyph's coverage as alpha, without the colour's own.
        let color_a = u32::from(color.a);
        buf.draw(&mut self.fonts, &mut self.cache, fg, |gx, gy, gw, gh, c| {
            let a = u32::from(c.a()) * color_a / 255;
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

/// A line may break at `c`: whitespace, but not the no-break spaces.
fn breaks(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}')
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
        // A word too long is cut by characters onto the next line.
        let (w, _) = text.measure("abcdef", &style);
        let lines = text.wrap("abcdefghijkl", &style, w, 3);
        assert_eq!(lines.concat(), "abcdefghijkl", "{lines:?}");
        // Tabs break lines too; a huge body is cut, not shaped whole.
        let w = text.measure("aaaa", &style).0;
        assert_eq!(text.wrap("aaaa\taaaa", &style, w, 2), ["aaaa", "aaaa"]);
        let huge = "word ".repeat(200_000);
        let lines = text.wrap(&huge, &style, 300, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].ends_with('…'));
        // Text left in a later paragraph: the last line shows "…".
        let lines = text.wrap("one\ntwo\nthree", &style, 1000, 2);
        assert_eq!(lines[0], "one");
        assert!(lines[1].ends_with('…'), "{lines:?}");
        // Empty lines count, but never past the limit.
        for (s, max) in [("a\nb\nc\nd\n\ne", 5), ("a\n\nb", 2), ("a\n\n\n\nb\nc", 3)] {
            let lines = text.wrap(s, &style, 1000, max);
            assert!(lines.len() <= max, "{s:?}: {lines:?}");
        }
        assert_eq!(text.wrap("a\n\nb", &style, 1000, 2), ["a", "b"]);
    }
}
