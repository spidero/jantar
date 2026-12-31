//! F3: a file shown over the whole window, read-only. Text in a fixed-width font,
//! other files as hex, pictures fitted to the window. Only the start of a big file is
//! read: the viewer is for a quick look, not for logs of gigabytes.
//!
//! A Lua plugin with `preview = true` may show a file its own way (Markdown as text with
//! headings, JSON indented): lines with styles, wrapped to the window. Tab switches
//! between the plugin's view and the file as it is.
//!
//! The keys of Total Commander's Lister: 1 text, 3 hex, 4 the usual view, A, S and 7 for
//! the encoding (E goes through all of them). Two files compared are shown here as well.
//!
//! Text is selected with the mouse (two clicks: a word, three: a line, Shift: up to here)
//! and copied with Ctrl+C as the file has it, not as the screen shows it.

use std::io::Read;
use std::path::{Path, PathBuf};

use jantar_config::Lang;
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::compare::{Diff, Note};
use crate::draw::{Look, fill, mix};
use crate::encoding::{Encoding, is_utf16};
use crate::select::{self, Originals, Pos, Selection, widen};
use crate::tr::{self, Msg, tr};

/// Text read at most.
const MAX_TEXT: u64 = 2 << 20;
/// Bytes shown as hex at most.
const MAX_HEX: u64 = 256 << 10;
/// Characters kept of a line (the rest is cut, lines are not wrapped).
const MAX_LINE: usize = 500;
/// A picture larger than this (either side) is scaled down once, when decoded.
const MAX_PICTURE: u32 = 4096;

pub enum Body {
    Lines {
        lines: Vec<String>,
        /// The file's own lines where `lines` differ from them.
        originals: Originals,
        /// Only the start of the file was read.
        cut: bool,
    },
    /// A picture being decoded.
    Loading,
    Picture(Pixmap),
    /// Two files side by side, `shift` characters scrolled to the side.
    Diff {
        diff: Box<Diff>,
        shift: usize,
    },
    Error(String),
}

/// How a line of a plugin's view looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// A heading: in the accent color, a rule under it.
    Head,
    Muted,
    /// Fixed-width, on a tinted band, not wrapped.
    Code,
}

impl Kind {
    pub fn from_name(name: &str) -> Self {
        match name {
            "head" | "heading" => Kind::Head,
            "muted" => Kind::Muted,
            "code" => Kind::Code,
            _ => Kind::Text,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub text: String,
}

/// A plugin's view of the file.
pub struct Preview {
    pub plugin: String,
    /// The plugin's name for people.
    pub title: String,
    /// None until the plugin answers.
    pub lines: Option<Vec<Line>>,
    /// `lines` as drawn.
    wrapped: Option<Wrapped>,
}

/// A plugin's lines wrapped to a width (px).
struct Wrapped {
    width: u32,
    lines: Vec<Line>,
    /// What was between each line and the one before it: a new line, or the space (or
    /// nothing) where a longer line was broken.
    joins: Vec<&'static str>,
    /// The whole lines where `lines` are cut.
    originals: Originals,
}

/// Where the lines were drawn last, for the pointer.
#[derive(Clone, Copy)]
struct Place {
    body: Rect,
    lh: u32,
    pad: u32,
    /// Two files compared: how wide the line numbers are.
    number_w: u32,
}

impl Preview {
    pub fn waiting(plugin: String, title: String) -> Self {
        Self {
            plugin,
            title,
            lines: None,
            wrapped: None,
        }
    }
}

pub struct Viewer {
    pub path: PathBuf,
    pub size: u64,
    pub body: Body,
    /// The first line shown.
    pub top: usize,
    pub preview: Option<Preview>,
    /// The file as it is, though a plugin has a view of it (Tab).
    pub raw: bool,
    /// How the file is read: chosen with a key, or as it seems to be.
    how: How,
    /// The encoding of the text shown (`None` when it is not text).
    pub encoding: Option<Encoding>,
    lang: Lang,
    selection: Option<Selection>,
    /// The button is held: the selection follows the pointer.
    pub selecting: bool,
    /// The selection was copied (said in the foot).
    copied: bool,
    place: Option<Place>,
    /// Beside a panel (the quick view), not over the window: what the foot says in
    /// place of the keys, which go to the panel.
    pub beside: Option<String>,
}

impl std::fmt::Debug for Viewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Viewer")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// How to show a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// A picture, text in the encoding it seems to be in, or hex.
    Auto,
    /// Text whatever it holds, in this encoding if given.
    Text(Option<Encoding>),
    Hex,
}

/// Whether `path` looks like a picture the viewer decodes.
pub fn is_picture(path: &Path) -> bool {
    image::ImageFormat::from_path(path).is_ok_and(|f| {
        matches!(
            f,
            image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP
        )
    })
}

impl Viewer {
    /// The viewer on `path`; a picture comes later, from [`decode`] in a thread.
    pub fn open(path: &Path, lang: Lang) -> Self {
        let mut v = Self {
            path: path.to_path_buf(),
            size: path.metadata().map(|m| m.len()).unwrap_or(0),
            body: Body::Loading,
            top: 0,
            preview: None,
            raw: false,
            how: How::Auto,
            encoding: None,
            lang,
            selection: None,
            selecting: false,
            copied: false,
            place: None,
            beside: None,
        };
        v.read_body();
        v
    }

    /// These lines, called `path` (what is not a file to read).
    pub fn of_lines(path: &Path, size: u64, lines: Vec<String>, lang: Lang) -> Self {
        Self {
            path: path.to_path_buf(),
            size,
            body: Body::Lines {
                lines,
                originals: Originals::new(),
                cut: false,
            },
            top: 0,
            preview: None,
            raw: false,
            how: How::Auto,
            encoding: None,
            lang,
            selection: None,
            selecting: false,
            copied: false,
            place: None,
            beside: None,
        }
    }

    /// Whether a file's own contents are shown (as text, hex or a picture).
    pub fn of_file(&self) -> bool {
        self.encoding.is_some() || matches!(self.body, Body::Picture(_))
    }

    /// Two files compared, at the first difference.
    pub fn of_diff(diff: Box<Diff>, lang: Lang) -> Self {
        Self {
            path: format!("{} ↔ {}", diff.names[0], diff.names[1]).into(),
            size: 0,
            top: diff.marks.first().map_or(0, |m| m.saturating_sub(3)),
            body: Body::Diff { diff, shift: 0 },
            preview: None,
            raw: false,
            how: How::Auto,
            encoding: None,
            lang,
            selection: None,
            selecting: false,
            copied: false,
            place: None,
            beside: None,
        }
    }

    fn read_body(&mut self) {
        self.encoding = None;
        self.body = if self.how == How::Auto && is_picture(&self.path) {
            Body::Loading
        } else {
            match read(&self.path, self.how, self.lang) {
                Ok((body, encoding)) => {
                    self.encoding = encoding;
                    body
                }
                Err(e) => Body::Error(e.to_string()),
            }
        };
    }

    /// Show the file another way, the place in a text kept for another encoding. False
    /// where there is no file (two compared).
    pub fn show_as(&mut self, how: How) -> bool {
        if matches!(self.body, Body::Diff { .. }) {
            return false;
        }
        let texts = self.encoding.is_some() && matches!(how, How::Text(_)) && self.plugin_view().is_none();
        self.how = how;
        self.unselect();
        // The usual view may be a plugin's.
        self.raw = how != How::Auto;
        if !texts {
            self.top = 0;
        }
        self.read_body();
        self.top = self.top.min(self.len().saturating_sub(1));
        true
    }

    /// To the next (`by` 1) or previous difference of two files compared.
    pub fn go_to_difference(&mut self, by: isize, rows: usize) -> bool {
        let Body::Diff { diff, .. } = &self.body else {
            return false;
        };
        // The one shown is the last at or above a few rows under the top.
        let here = self.top + 3;
        let to = if by > 0 {
            diff.marks.iter().find(|m| **m > here)
        } else {
            diff.marks.iter().rev().find(|m| **m < here)
        };
        let Some(&to) = to else { return false };
        self.top = to.saturating_sub(3);
        self.scroll(0, rows);
        true
    }

    /// Two files compared: `by` characters to the side.
    pub fn sideways(&mut self, by: isize) -> bool {
        let Body::Diff { diff, shift } = &mut self.body else {
            return false;
        };
        let longest = diff.lines.iter().flatten().map(|l| l.chars().count()).max();
        *shift = shift
            .saturating_add_signed(by)
            .min(longest.unwrap_or(0).saturating_sub(1));
        true
    }

    /// The plugin's view, when it is the one shown (it may still be waiting).
    fn plugin_view(&self) -> Option<&Preview> {
        self.preview.as_ref().filter(|_| !self.raw)
    }

    fn len(&self) -> usize {
        if let Some(p) = self.plugin_view() {
            return p.wrapped.as_ref().map_or(0, |w| w.lines.len());
        }
        match &self.body {
            Body::Lines { lines, .. } => lines.len(),
            Body::Diff { diff, .. } => diff.rows.len(),
            _ => 0,
        }
    }

    /// Tab: the plugin's view ↔ the file as it is; false when there is nothing to switch.
    pub fn toggle(&mut self) -> bool {
        if !self.preview.as_ref().is_some_and(|p| p.lines.is_some()) {
            return false;
        }
        self.raw = !self.raw;
        self.unselect();
        self.top = 0;
        true
    }

    /// The plugin answered for `path`: its lines, or none (the file is shown as it is).
    pub fn previewed(&mut self, plugin: &str, path: &Path, lines: Option<Vec<Line>>) {
        if self.path != path || !self.preview.as_ref().is_some_and(|p| p.plugin == plugin) {
            return;
        }
        if !self.raw {
            self.unselect();
        }
        match lines {
            Some(lines) => {
                if let Some(p) = &mut self.preview {
                    p.lines = Some(lines);
                    p.wrapped = None;
                }
            }
            None => self.preview = None,
        }
    }

    /// The plugin was turned off: a view it still owed is not waited for.
    pub fn plugin_off(&mut self, plugin: &str) {
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.plugin == plugin && p.lines.is_none())
        {
            self.preview = None;
        }
    }

    /// The line `i` as shown, of the file `side` when two are compared.
    fn shown(&self, side: usize, i: usize) -> Option<&str> {
        if let Some(p) = self.plugin_view() {
            return Some(&p.wrapped.as_ref()?.lines.get(i)?.text);
        }
        match &self.body {
            Body::Lines { lines, .. } => lines.get(i).map(String::as_str),
            Body::Diff { diff, .. } => {
                let row = diff.rows.get(i)?;
                let n = [row.left, row.right][side]?;
                diff.lines[side].get(n).map(String::as_str)
            }
            _ => None,
        }
    }

    /// The part of line `i` on screen (its bytes), the x it starts at and its style.
    fn drawn<'a>(
        &self,
        side: usize,
        i: usize,
        place: &Place,
        look: &'a Look,
        s: f32,
    ) -> (usize, usize, u32, Style<'a>) {
        let len = self.shown(side, i).map_or(0, str::len);
        let mut st = Style {
            font: "monospace",
            px: look.font_px * s * 0.95,
            color: look.fg,
        };
        if let Some(p) = self.plugin_view() {
            let line = p.wrapped.as_ref().and_then(|w| w.lines.get(i));
            if line.is_some_and(|l| l.kind != Kind::Code) {
                st.font = &look.font;
            }
        } else if let Body::Diff { shift, .. } = &self.body {
            st = diff_style(look, place.lh);
            let half = place.body.w / 2;
            let line = self.shown(side, i).unwrap_or_default();
            let byte = |n: usize| line.char_indices().nth(n).map_or(len, |(b, _)| b);
            let x = place.body.x + side as u32 * half + place.pad / 2 + place.number_w;
            return (byte(*shift), byte(shift + diff_fits(half, &st)), x, st);
        }
        (0, len, place.pad, st)
    }

    /// Whether there is text at (`x`, `y`) to select.
    pub fn over_text(&self, x: i32, y: i32) -> bool {
        self.len() > 0 && self.place.is_some_and(|p| crate::draw::inside(&p.body, x, y))
    }

    /// The place nearest to (`x`, `y`), in the file `side`.
    fn pos_at(&self, text: &mut Text, look: &Look, s: f32, side: usize, (x, y): (i32, i32)) -> Option<Pos> {
        let place = self.place?;
        let last = self.len().checked_sub(1)?;
        let row = (y - place.body.y as i32).div_euclid(place.lh.max(1) as i32);
        let rows = (place.body.h / place.lh.max(1)).max(1) as i32;
        let line = self.top + row.clamp(0, rows - 1) as usize;
        if line > last {
            // Under the last line: its end.
            let at = self.shown(side, last).map_or(0, str::len);
            return Some(Pos { line: last, at });
        }
        let (a, b, left, st) = self.drawn(side, line, &place, look, s);
        let shown = self.shown(side, line).unwrap_or_default();
        let at = a + select::nearest(text, &shown[a..b], &st, x - left as i32);
        Some(Pos { line, at })
    }

    fn unselect(&mut self) {
        self.selection = None;
        self.selecting = false;
        self.copied = false;
    }

    /// A press of the left button, the `clicks`-th at this place: a selection starts here,
    /// or takes the word or the line; with `extend` the one there is ends here.
    pub fn press(&mut self, text: &mut Text, look: &Look, s: f32, at: (i32, i32), clicks: u8, extend: bool) {
        if !self.over_text(at.0, at.1) {
            return;
        }
        let kept = self.selection.filter(|_| extend);
        let two = matches!(self.body, Body::Diff { .. }) && self.plugin_view().is_none();
        let half = self.place.map_or(0, |p| p.body.w / 2) as i32;
        let side = kept.map_or(usize::from(two && at.0 >= half), |k| k.side);
        self.unselect();
        let Some(pos) = self.pos_at(text, look, s, side, at) else {
            return;
        };
        let line = self.shown(side, pos.line).unwrap_or_default();
        let (from, to) = match (kept, clicks) {
            (Some(k), _) => (k.from, pos),
            (None, 2) => {
                let (a, b) = select::word(line, pos.at);
                (Pos { at: a, ..pos }, Pos { at: b, ..pos })
            }
            (None, 3) => (
                Pos { at: 0, ..pos },
                Pos {
                    at: line.len(),
                    ..pos
                },
            ),
            _ => (pos, pos),
        };
        self.selection = Some(Selection { from, to, side });
        self.selecting = kept.is_some() || clicks == 1;
    }

    /// The pointer moved with the button held; whether the selection changed.
    pub fn select_to(&mut self, text: &mut Text, look: &Look, s: f32, at: (i32, i32)) -> bool {
        let Some(sel) = self.selection.filter(|_| self.selecting) else {
            return false;
        };
        let Some(to) = self.pos_at(text, look, s, sel.side, at) else {
            return false;
        };
        self.selection = Some(Selection { to, ..sel });
        to != sel.to
    }

    /// Lines to scroll by while the pointer is held at `y`, above or under the text (the
    /// farther, the faster).
    pub fn pull(&self, y: i32) -> isize {
        let Some(p) = self.place.filter(|_| self.selecting) else {
            return 0;
        };
        let (top, bottom) = (p.body.y as i32, (p.body.y + p.body.h) as i32);
        let lh = p.lh.max(1) as i32;
        let by = if y < top {
            (y - top) / lh - 1
        } else if y >= bottom {
            (y - bottom) / lh + 1
        } else {
            0
        };
        by.clamp(-10, 10) as isize
    }

    /// Ctrl+A: everything shown (of two files, the one with the selection).
    pub fn select_all(&mut self) {
        let Some(last) = self.len().checked_sub(1) else {
            return;
        };
        let side = self.selection.map_or(0, |s| s.side);
        self.unselect();
        self.selection = Some(Selection {
            from: Pos { line: 0, at: 0 },
            to: Pos {
                line: last,
                at: self.shown(side, last).map_or(0, str::len),
            },
            side,
        });
    }

    /// Ctrl+C: the text selected, as the file has it.
    pub fn copy(&mut self) -> Option<String> {
        let copied = self.selected()?;
        self.copied = true;
        Some(copied)
    }

    fn selected(&self) -> Option<String> {
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let (from, to) = sel.ordered();
        let wrapped = self.plugin_view().map(|p| p.wrapped.as_ref());
        let mut out = String::new();
        let mut first = true;
        for i in from.line..=to.line {
            // A place where the other file has a line and this one does not.
            let Some(shown) = self.shown(sel.side, i) else {
                continue;
            };
            let (a, b) = sel.of_line(i, shown.len())?;
            let (original, join) = match (&wrapped, &self.body) {
                (Some(w), _) => (
                    w.and_then(|w| w.originals.get(&i)),
                    w.and_then(|w| w.joins.get(i).copied()).unwrap_or("\n"),
                ),
                (None, Body::Lines { originals, .. }) => (originals.get(&i), "\n"),
                (None, Body::Diff { diff, .. }) => {
                    let row = &diff.rows[i];
                    let n = [row.left, row.right][sel.side];
                    (n.and_then(|n| diff.originals[sel.side].get(&n)), "\n")
                }
                _ => (None, "\n"),
            };
            let piece = select::piece(original, shown, a, b);
            if first {
                out += piece;
            } else {
                out += join;
                // The indentation repeated on the rest of a broken line is not in the text.
                out += if join == "\n" { piece } else { piece.trim_start() };
            }
            first = false;
        }
        (!out.is_empty()).then_some(out)
    }

    /// The selection over the lines drawn.
    fn draw_selection(&self, pm: &mut Pixmap, text: &mut Text, look: &Look, s: f32, rows: usize) {
        let (Some(sel), Some(place)) = (self.selection.filter(|s| !s.is_empty()), self.place) else {
            return;
        };
        let last = sel.ordered().1.line;
        let mut color = look.accent;
        color.a = 90;
        for i in self.top..(self.top + rows).min(self.len()) {
            let Some(shown) = self.shown(sel.side, i) else {
                continue;
            };
            let Some((a, b)) = sel.of_line(i, shown.len()) else {
                continue;
            };
            let (start, end, left, st) = self.drawn(sel.side, i, &place, look, s);
            let x = |text: &mut Text, at: usize| {
                left + select::width(text, &shown[start..at.clamp(start, end)], &st)
            };
            let from = x(text, a);
            // The end of the line is selected too: seen also on an empty one.
            let to = x(text, b) + if i < last { place.lh / 3 } else { 0 };
            let two = matches!(self.body, Body::Diff { .. }) && self.plugin_view().is_none();
            let right = if two && sel.side == 0 {
                place.body.w / 2
            } else {
                place.body.w
            };
            let y = place.body.y + (i - self.top) as u32 * place.lh;
            let w = to.min(right).saturating_sub(from);
            fill(pm, from, y, w, place.lh, color);
        }
    }

    /// Scroll by `by` lines, `rows` of them on screen.
    pub fn scroll(&mut self, by: isize, rows: usize) {
        let last = self.len().saturating_sub(rows.max(1));
        self.top = self.top.saturating_add_signed(by).min(last);
    }

    /// Lines that fit in a `h` tall window.
    pub fn rows(h: u32, s: f32, look: &Look) -> usize {
        let (head, foot, lh) = Self::metrics(s, look);
        (h.saturating_sub(head + foot) / lh.max(1)) as usize
    }

    fn metrics(s: f32, look: &Look) -> (u32, u32, u32) {
        let px = look.font_px * s;
        let head = line_height(px) + (12.0 * s) as u32;
        let foot = line_height(px * 0.86) + (10.0 * s) as u32;
        (head, foot, line_height(px * 0.95))
    }

    pub fn draw(&mut self, pm: &mut Pixmap, text: &mut Text, look: &Look, s: f32, lang: Lang) {
        let (w, h) = (pm.width(), pm.height());
        let px = look.font_px * s;
        let (head, foot, lh) = Self::metrics(s, look);
        let pad = (10.0 * s) as u32;
        let page_bg = mix(look.bg, look.fg, 0.03);
        fill(pm, 0, 0, w, h, page_bg);

        // Head: the name, its size and what it is shown as.
        let band = if self.beside.is_some() {
            mix(look.bg, look.fg, 0.12)
        } else {
            look.accent
        };
        fill(pm, 0, 0, w, head, band);
        let fg = crate::draw::on(band);
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut title = match &self.body {
            Body::Diff { diff, .. } => self.diff_title(diff, lang),
            _ => format!("{name} · {}", tr::size(lang, self.size)),
        };
        if let Some(p) = self.plugin_view() {
            title += &format!(" · {}", p.title);
        } else if let Body::Picture(p) = &self.body {
            title += &format!(" · {}×{}", p.width(), p.height());
        } else if let Some(e) = self.encoding {
            title += &format!(" · {}", e.name());
        }
        let st = Style {
            font: &look.font,
            px,
            color: fg,
        };
        let full = Rect { x: 0, y: 0, w, h };
        let title = text.ellipsize(&title, &st, w.saturating_sub(2 * pad));
        text.draw(
            pm,
            &title,
            &st,
            pad as i32,
            (head.saturating_sub(line_height(px)) / 2) as i32,
            full,
        );

        let body = Rect {
            x: 0,
            y: head,
            w,
            h: h.saturating_sub(head + foot),
        };
        let muted = mix(look.fg, look.bg, 0.45);
        let mut note = None;
        let rows = (body.h / lh.max(1)) as usize;
        if self.plugin_view().is_some() {
            let width = w.saturating_sub(2 * pad);
            let ui = Style {
                font: &look.font,
                px: px * 0.95,
                color: look.fg,
            };
            if let Some(p) = &mut self.preview
                && let Some(lines) = &p.lines
                && p.wrapped.as_ref().is_none_or(|w| w.width != width)
            {
                p.wrapped = Some(wrap(lines, text, &ui, width));
                self.unselect();
            }
            let last = self.len().saturating_sub(rows.max(1));
            self.top = self.top.min(last);
            if let Some(w) = self.preview.as_ref().and_then(|p| p.wrapped.as_ref()) {
                draw_lines(pm, text, look, &ui, &w.lines, self.top, rows, (body, lh, pad));
            }
        } else {
            match &self.body {
                Body::Lines { lines, cut, .. } => {
                    let mono = Style {
                        font: "monospace",
                        px: px * 0.95,
                        color: look.fg,
                    };
                    for (i, line) in lines.iter().skip(self.top).take(rows).enumerate() {
                        let y = body.y + i as u32 * lh;
                        text.draw(pm, line, &mono, pad as i32, y as i32, body);
                    }
                    if *cut {
                        note = Some(tr(lang, Msg::Truncated));
                    }
                }
                Body::Picture(p) => {
                    // Fitted (only made smaller), centered.
                    let k = (body.w as f32 / p.width() as f32)
                        .min(body.h as f32 / p.height() as f32)
                        .min(1.0);
                    let (pw, ph) = (p.width() as f32 * k, p.height() as f32 * k);
                    let x = (body.w as f32 - pw) / 2.0;
                    let y = body.y as f32 + (body.h as f32 - ph) / 2.0;
                    let paint = PixmapPaint {
                        quality: FilterQuality::Bilinear,
                        ..PixmapPaint::default()
                    };
                    pm.draw_pixmap(
                        0,
                        0,
                        p.as_ref(),
                        &paint,
                        Transform::from_row(k, 0.0, 0.0, k, x, y),
                        None,
                    );
                }
                Body::Diff { diff, shift } => {
                    draw_diff(pm, text, look, diff, *shift, self.top, (body, lh, pad));
                }
                Body::Loading => {}
                Body::Error(e) => {
                    let st = Style {
                        font: &look.font,
                        px,
                        color: look.fg,
                    };
                    let line = format!("{}: {e}", tr(lang, Msg::CannotView));
                    text.draw(pm, &line, &st, pad as i32, (body.y + pad) as i32, body);
                }
            }
        }

        let number_w = match &self.body {
            Body::Diff { diff, .. } => diff_numbers(diff, text, &diff_style(look, lh), pad).1,
            _ => 0,
        };
        self.place = Some(Place {
            body,
            lh,
            pad,
            number_w,
        });
        self.draw_selection(pm, text, look, s, rows);

        // Foot: the keys, and a note when only the start is shown.
        let fy = h.saturating_sub(foot);
        fill(pm, 0, fy, w, foot, mix(look.bg, look.fg, 0.07));
        let small = px * 0.86;
        let ss = Style {
            font: &look.font,
            px: small,
            color: muted,
        };
        let ty = (fy + foot.saturating_sub(line_height(small)) / 2) as i32;
        let mut line = tr(lang, Msg::ViewerKeys).to_string();
        let keys = match self.body {
            Body::Diff { .. } => Msg::DiffKeys,
            _ => Msg::ViewerText,
        };
        line = format!("{line} · {}", tr(lang, keys));
        if let Some(text) = &self.beside {
            line = text.clone();
        } else if self.preview.as_ref().is_some_and(|p| p.lines.is_some()) {
            line = format!("{line} · {}", tr(lang, Msg::ViewerTab));
        }
        if let Some(note) = note.filter(|_| self.plugin_view().is_none()) {
            line = format!("{note} · {line}");
        }
        let len = self.len();
        let has_lines =
            self.plugin_view().is_some() || matches!(self.body, Body::Lines { .. } | Body::Diff { .. });
        if has_lines && len > 0 {
            let end = (self.top + rows).min(len);
            line = format!("{}–{} / {} · {line}", self.top + 1, end, len);
        }
        if has_lines && len > 0 && self.beside.is_none() {
            let selected = self.selection.is_some_and(|s| !s.is_empty());
            line = match (self.copied, selected) {
                (true, _) => format!("{} · {line}", tr(lang, Msg::ViewerCopied)),
                (_, true) => format!("{} · {line}", tr(lang, Msg::ViewerCopy)),
                _ => format!("{line} · {}", tr(lang, Msg::ViewerSelect)),
            };
        }
        let line = text.ellipsize(&line, &ss, w.saturating_sub(2 * pad));
        text.draw(pm, &line, &ss, pad as i32, ty, full);
    }

    fn diff_title(&self, diff: &Diff, lang: Lang) -> String {
        let note = match diff.note {
            Note::Count => tr(lang, Msg::DiffCount).replace("{n}", &diff.marks.len().to_string()),
            Note::LineEnds => tr(lang, Msg::DiffEnds).into(),
            Note::Encodings => tr(lang, Msg::DiffEncoding).into(),
            Note::FirstByte(n) => tr(lang, Msg::DiffFirst).replace("{n}", &n.to_string()),
        };
        format!("{} · {note}", self.path.display())
    }
}

fn diff_style(look: &Look, lh: u32) -> Style<'static> {
    Style {
        font: "monospace",
        px: lh as f32 * 0.7,
        color: look.fg,
    }
}

/// The characters drawn at most in half a window (none is narrower than a third of the
/// font's size).
fn diff_fits(half: u32, mono: &Style) -> usize {
    (half as f32 / (mono.px / 3.0).max(1.0)) as usize + 1
}

/// The digits of the line numbers, and how wide they are with the space after them.
fn diff_numbers(diff: &Diff, text: &mut Text, mono: &Style, pad: u32) -> (usize, u32) {
    let digits = diff.lines[0].len().max(diff.lines[1].len()).max(1).ilog10() as usize + 1;
    if diff.hex {
        return (digits, 0);
    }
    (digits, text.measure(&"0".repeat(digits), mono).0 + pad)
}

/// Two files side by side: the lines with their numbers, what differs on a red (left) or
/// green (right) band, nothing beside a line the other file does not have.
fn draw_diff(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    diff: &Diff,
    shift: usize,
    top: usize,
    (body, lh, pad): (Rect, u32, u32),
) {
    let mono = diff_style(look, lh);
    let half = body.w / 2;
    let (digits, number_w) = diff_numbers(diff, text, &mono, pad);
    let numbers = Style {
        color: mix(look.fg, look.bg, 0.55),
        ..mono
    };
    let tints = [
        jantar_config::Color::rgb(0xd0, 0x3a, 0x3a),
        jantar_config::Color::rgb(0x2e, 0x9e, 0x4f),
    ]
    .map(|c| mix(look.bg, c, 0.24));
    let nothing = mix(look.bg, look.fg, 0.1);
    let shown = (body.h / lh.max(1)) as usize;
    let fits = diff_fits(half, &mono);
    for (i, row) in diff.rows.iter().skip(top).take(shown).enumerate() {
        let y = body.y + i as u32 * lh;
        for (side, line) in [row.left, row.right].into_iter().enumerate() {
            let x = body.x + side as u32 * half;
            let Some(n) = line else {
                fill(pm, x, y, half, lh, nothing);
                continue;
            };
            if !row.same {
                fill(pm, x, y, half, lh, tints[side]);
            }
            if !diff.hex {
                let n = format!("{:>digits$}", n + 1);
                text.draw(pm, &n, &numbers, (x + pad / 2) as i32, y as i32, body);
            }
            let clip = Rect {
                x: x + pad / 2 + number_w,
                y: body.y,
                w: half.saturating_sub(pad / 2 + number_w),
                h: body.h,
            };
            let Some(line) = diff.lines[side].get(n) else {
                continue;
            };
            let line: String = line.chars().skip(shift).take(fits).collect();
            text.draw(pm, &line, &mono, clip.x as i32, y as i32, clip);
        }
    }
    fill(pm, body.x + half, body.y, 1, body.h, mix(look.bg, look.fg, 0.25));
}

/// A plugin's lines as drawn in `width` px: text wrapped by words (an empty line kept),
/// code cut like a file's lines.
fn wrap(lines: &[Line], text: &mut Text, style: &Style, width: u32) -> Wrapped {
    let mut out = Wrapped {
        width,
        lines: Vec::with_capacity(lines.len()),
        joins: Vec::with_capacity(lines.len()),
        originals: Originals::new(),
    };
    for l in lines {
        if l.kind == Kind::Code || l.text.trim().is_empty() {
            let shown = cut_line(&widen(&l.text));
            if shown != l.text {
                out.originals.insert(out.lines.len(), l.text.clone());
            }
            out.lines.push(Line {
                kind: l.kind,
                text: shown,
            });
            out.joins.push("\n");
            continue;
        }
        // Indentation (a nested list) stays in front of every piece.
        let rest = l.text.trim_start();
        let indent = &l.text[..l.text.len() - rest.len()];
        let indent_w = if indent.is_empty() {
            0
        } else {
            let with = text.measure(&format!("{indent}x"), style).0;
            with.saturating_sub(text.measure("x", style).0)
        };
        let inner = width.saturating_sub(indent_w).max(width / 2);
        // The text after the pieces so far: whether a space was where it was broken.
        let mut left = rest;
        for (n, piece) in text.wrap(rest, style, inner, usize::MAX).into_iter().enumerate() {
            let spaced = left.starts_with(char::is_whitespace);
            left = left.trim_start().strip_prefix(piece.as_str()).unwrap_or_default();
            out.lines.push(Line {
                kind: l.kind,
                text: format!("{indent}{piece}"),
            });
            out.joins.push(match n {
                0 => "\n",
                _ if spaced => " ",
                _ => "",
            });
        }
    }
    out
}

/// `rows` of `lines` from `top` in `body`, `lh` px a line.
#[allow(clippy::too_many_arguments)]
fn draw_lines(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    ui: &Style,
    lines: &[Line],
    top: usize,
    rows: usize,
    (body, lh, pad): (Rect, u32, u32),
) {
    let muted = mix(look.fg, look.bg, 0.45);
    for (i, line) in lines.iter().skip(top).take(rows).enumerate() {
        let y = body.y + i as u32 * lh;
        let mut st = *ui;
        match line.kind {
            Kind::Text => {}
            Kind::Head => {
                st.color = look.accent;
                let rule = mix(look.accent, look.bg, 0.6);
                fill(pm, pad, y + lh - 2, body.w.saturating_sub(2 * pad), 1, rule);
            }
            Kind::Muted => st.color = muted,
            Kind::Code => {
                st.font = "monospace";
                fill(
                    pm,
                    pad / 2,
                    y,
                    body.w.saturating_sub(pad),
                    lh,
                    mix(look.bg, look.fg, 0.06),
                );
            }
        }
        text.draw(pm, &line.text, &st, pad as i32, y as i32, body);
    }
}

/// A line cut at [`MAX_LINE`] characters.
fn cut_line(l: &str) -> String {
    match l.char_indices().nth(MAX_LINE) {
        Some((i, _)) => format!("{}…", &l[..i]),
        None => l.to_owned(),
    }
}

/// The file as `how` says: text as lines with its encoding, or hex (when nothing is said,
/// a NUL in its start means it is not text).
fn read(path: &Path, how: How, lang: Lang) -> std::io::Result<(Body, Option<Encoding>)> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut data = Vec::new();
    file.take(MAX_TEXT).read_to_end(&mut data)?;
    let binary = match how {
        How::Auto => !is_utf16(&data) && data.iter().take(8192).any(|&b| b == 0),
        How::Text(_) => false,
        How::Hex => true,
    };
    if binary {
        let cut = size > MAX_HEX;
        data.truncate(MAX_HEX as usize);
        let lines = hex(&data, 0);
        let originals = Originals::new();
        return Ok((
            Body::Lines {
                lines,
                originals,
                cut,
            },
            None,
        ));
    }
    let encoding = match how {
        How::Text(Some(e)) => e,
        _ => Encoding::guess(&data, lang),
    };
    let text = encoding.decode(&data);
    let mut originals = Originals::new();
    let lines = text.lines().enumerate().map(|(i, l)| {
        let shown = cut_line(&widen(l));
        if shown != l {
            originals.insert(i, l.to_owned());
        }
        shown
    });
    let lines = lines.collect();
    let cut = size > MAX_TEXT;
    Ok((
        Body::Lines {
            lines,
            originals,
            cut,
        },
        Some(encoding),
    ))
}

/// 16 bytes a line: offset (`data` starts at `from`), bytes, printable characters.
pub fn hex(data: &[u8], from: u64) -> Vec<String> {
    data.chunks(16)
        .enumerate()
        .map(|(i, chunk)| {
            let mut line = format!("{:08x}  ", from + i as u64 * 16);
            for j in 0..16 {
                match chunk.get(j) {
                    Some(b) => line += &format!("{b:02x} "),
                    None => line += "   ",
                }
                if j == 7 {
                    line.push(' ');
                }
            }
            line.push(' ');
            line.extend(chunk.iter().map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            }));
            line
        })
        .collect()
}

/// Decode the picture at `path` (run it in a thread): premultiplied, at most
/// [`MAX_PICTURE`] a side.
pub fn decode(path: &Path) -> Result<Pixmap, String> {
    let img = open_picture(path, None)?;
    let img = if img.width() > MAX_PICTURE || img.height() > MAX_PICTURE {
        img.thumbnail(MAX_PICTURE, MAX_PICTURE)
    } else {
        img
    };
    to_pixmap(img)
}

/// The picture at `path`, turned as its camera says; decoding takes at most `memory` bytes
/// (by default the image crate's limit, 512 MiB).
pub fn open_picture(path: &Path, memory: Option<u64>) -> Result<image::DynamicImage, String> {
    use image::ImageDecoder;
    let read = || -> image::ImageResult<image::DynamicImage> {
        let mut reader = image::ImageReader::open(path)?;
        let mut limits = image::Limits::default();
        if memory.is_some() {
            limits.max_alloc = memory;
        }
        let most = limits.max_alloc;
        reader.limits(limits);
        let mut decoder = reader.into_decoder()?;
        // The decoder's own limits leave out the picture itself: a small file can be huge.
        if most.is_some_and(|most| decoder.total_bytes() > most) {
            let kind = image::error::LimitErrorKind::InsufficientMemory;
            return Err(image::ImageError::Limits(image::error::LimitError::from_kind(
                kind,
            )));
        }
        let turned = decoder.orientation();
        let mut img = image::DynamicImage::from_decoder(decoder)?;
        if let Ok(turned) = turned {
            img.apply_orientation(turned);
        }
        Ok(img)
    };
    read().map_err(|e| e.to_string())
}

/// `img` premultiplied, ready to draw.
pub fn to_pixmap(img: image::DynamicImage) -> Result<Pixmap, String> {
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
    let size = tiny_skia::IntSize::from_wh(w, h).ok_or("empty picture")?;
    Pixmap::from_vec(data, size).ok_or_else(|| "bad picture".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_too_large_for_memory_is_refused() {
        let file = std::env::temp_dir().join(format!("amber-large-{}.png", std::process::id()));
        image::RgbImage::new(200, 100).save(&file).expect("save");
        assert!(open_picture(&file, Some(200 * 100 * 3 - 1)).is_err());
        assert!(open_picture(&file, None).is_ok());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn hex_lines() {
        let lines = hex(b"Hello\0world, and more bytes", 0);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("00000000  48 65 6c 6c 6f 00 "));
        assert!(lines[0].ends_with("Hello.world, and"));
        assert!(lines[1].starts_with("00000010  "));
    }

    fn look() -> Look {
        let c = jantar_config::Color::rgb;
        Look {
            bg: c(255, 255, 255),
            fg: c(0, 0, 0),
            accent: c(200, 120, 0),
            font: "sans-serif".into(),
            font_px: 14.0,
        }
    }

    /// Drawn once, so that the pointer has places to point at.
    fn drawn(v: &mut Viewer, text: &mut Text, look: &Look) {
        let mut pm = Pixmap::new(600, 300).expect("pixmap");
        v.draw(&mut pm, text, look, 1.0, Lang::En);
    }

    #[test]
    fn selected_text_is_copied_as_the_file_has_it() {
        let file = std::env::temp_dir().join(format!("amber-select-{}.txt", std::process::id()));
        let long = "x".repeat(MAX_LINE + 50);
        let whole = format!("one two\n\tthree\n\n{long}\nlast");
        std::fs::write(&file, &whole).expect("write");
        let (mut text, look) = (Text::new(), look());
        let mut v = Viewer::open(&file, Lang::En);
        assert_eq!(v.copy(), None);
        drawn(&mut v, &mut text, &look);
        v.select_all();
        assert_eq!(v.copy().as_deref(), Some(whole.as_str()));

        let place = v.place.expect("place");
        let y = |line: u32| (place.body.y + line * place.lh + place.lh / 2) as i32;
        // Two clicks: a word; three: the line, its tab as well.
        v.press(&mut text, &look, 1.0, (place.pad as i32 + 2, y(0)), 2, false);
        assert_eq!(v.copy().as_deref(), Some("one"));
        v.press(&mut text, &look, 1.0, (place.pad as i32 + 60, y(1)), 3, false);
        assert_eq!(v.copy().as_deref(), Some("\tthree"));
        // Dragged backwards, from past the end of a line to the start of the first.
        v.press(&mut text, &look, 1.0, (590, y(1)), 1, false);
        assert!(v.select_to(&mut text, &look, 1.0, (0, y(0))));
        assert_eq!(v.copy().as_deref(), Some("one two\n\tthree"));
        // Shift+click moves the other end; a plain click selects nothing.
        v.press(&mut text, &look, 1.0, (590, y(0)), 1, true);
        assert_eq!(v.copy().as_deref(), Some("\n\tthree"));
        v.press(&mut text, &look, 1.0, (590, y(0)), 1, false);
        assert_eq!(v.copy(), None);
        // Held under the window: scrolled down; read another way: nothing selected.
        assert!(v.pull(299) > 0 && v.pull(y(0)) == 0);
        v.select_all();
        assert!(v.show_as(How::Hex));
        assert_eq!(v.copy(), None);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_broken_line_of_a_plugin_is_copied_whole() {
        let file = std::env::temp_dir().join(format!("amber-wrap-{}.md", std::process::id()));
        std::fs::write(&file, "# x").expect("write");
        let (mut text, look) = (Text::new(), look());
        let mut v = Viewer::open(&file, Lang::En);
        v.preview = Some(Preview::waiting("md".into(), "Markdown".into()));
        let lines = [
            (Kind::Head, "Title".to_string()),
            (Kind::Text, format!("  - {}end", "some words here ".repeat(20))),
            (Kind::Text, "w".repeat(300)),
            (Kind::Code, "\tcode".to_string()),
        ]
        .map(|(kind, text)| Line { kind, text })
        .to_vec();
        v.previewed("md", &file, Some(lines.clone()));
        drawn(&mut v, &mut text, &look);
        assert!(v.len() > lines.len() + 2);
        v.select_all();
        let whole: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(v.copy(), Some(whole.join("\n")));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn one_of_two_files_compared_is_copied() {
        let dir = std::env::temp_dir().join(format!("amber-two-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "one\n\ttwo\nthree\n").expect("write");
        std::fs::write(&b, "one\nthree\nfour\n").expect("write");
        let stop = std::sync::atomic::AtomicBool::new(false);
        let Ok(crate::compare::Outcome::Differ(diff)) = crate::compare::compare(&a, &b, Lang::En, &stop)
        else {
            panic!("the same");
        };
        let (mut text, look) = (Text::new(), look());
        let mut v = Viewer::of_diff(diff, Lang::En);
        drawn(&mut v, &mut text, &look);
        v.select_all();
        assert_eq!(v.copy().as_deref(), Some("one\n\ttwo\nthree"));
        // A click in the right one, then all of it: no line for what only the left has.
        let y = v.place.map_or(0, |p| p.body.y + p.lh / 2) as i32;
        v.press(&mut text, &look, 1.0, (450, y), 1, false);
        v.select_all();
        assert_eq!(v.copy().as_deref(), Some("one\nthree\nfour"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_and_binary() {
        let dir = std::env::temp_dir().join(format!("amber-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let t = dir.join("a.txt");
        std::fs::write(&t, "one\n\ttwo\n").expect("write");
        match read(&t, How::Auto, Lang::En).expect("read").0 {
            Body::Lines { lines, cut, .. } => {
                assert_eq!(lines, vec!["one", "    two"]);
                assert!(!cut);
            }
            _ => panic!("not text"),
        }
        let b = dir.join("b.bin");
        std::fs::write(&b, [0u8, 1, 2, 3]).expect("write");
        match read(&b, How::Auto, Lang::En).expect("read").0 {
            Body::Lines { lines, .. } => assert!(lines[0].starts_with("00000000  00 01 02 03")),
            _ => panic!("not hex"),
        }
        // As told: text as hex, and cp1250 read right or as another encoding.
        let p = dir.join("p.txt");
        std::fs::write(&p, b"\xbf\xf3\xb3w").expect("write");
        let mut v = Viewer::open(&p, Lang::Pl);
        let first = |v: &Viewer| match &v.body {
            Body::Lines { lines, .. } => lines[0].clone(),
            _ => String::new(),
        };
        assert_eq!((first(&v).as_str(), v.encoding), ("żółw", Some(Encoding::Cp1250)));
        assert!(v.show_as(How::Text(Some(Encoding::Cp1252))));
        assert_eq!(first(&v), "¿ó³w");
        assert!(v.show_as(How::Hex));
        assert!(first(&v).starts_with("00000000  bf f3 b3 77") && v.encoding.is_none());
        assert!(v.show_as(How::Auto));
        assert_eq!(first(&v), "żółw");
        assert!(is_picture(Path::new("x.JPG")) && !is_picture(Path::new("x.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
