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

use std::io::Read;
use std::path::{Path, PathBuf};

use jantar_config::Lang;
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::compare::{Diff, Note};
use crate::draw::{Look, fill, mix};
use crate::encoding::{Encoding, is_utf16};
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
    /// `lines` as drawn: wrapped to a width (px).
    wrapped: Option<(u32, Vec<Line>)>,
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
        };
        v.read_body();
        v
    }

    /// Two files compared, at the first difference.
    pub fn of_diff(diff: Diff, lang: Lang) -> Self {
        Self {
            path: format!("{} ↔ {}", diff.names[0], diff.names[1]).into(),
            size: 0,
            top: diff.marks.first().map_or(0, |m| m.saturating_sub(3)),
            body: Body::Diff {
                diff: Box::new(diff),
                shift: 0,
            },
            preview: None,
            raw: false,
            how: How::Auto,
            encoding: None,
            lang,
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
            return p.wrapped.as_ref().map_or(0, |(_, l)| l.len());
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
        self.top = 0;
        true
    }

    /// The plugin answered for `path`: its lines, or none (the file is shown as it is).
    pub fn previewed(&mut self, plugin: &str, path: &Path, lines: Option<Vec<Line>>) {
        if self.path != path || !self.preview.as_ref().is_some_and(|p| p.plugin == plugin) {
            return;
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
        fill(pm, 0, 0, w, head, look.accent);
        let fg = crate::draw::on(look.accent);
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
                && p.wrapped.as_ref().is_none_or(|(at, _)| *at != width)
            {
                p.wrapped = Some((width, wrap(lines, text, &ui, width)));
            }
            let last = self.len().saturating_sub(rows.max(1));
            self.top = self.top.min(last);
            if let Some((_, lines)) = self.preview.as_ref().and_then(|p| p.wrapped.as_ref()) {
                draw_lines(pm, text, look, &ui, lines, self.top, rows, (body, lh, pad));
            }
        } else {
            match &self.body {
                Body::Lines { lines, cut } => {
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
        if self.preview.as_ref().is_some_and(|p| p.lines.is_some()) {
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
    let mono = Style {
        font: "monospace",
        px: lh as f32 * 0.7,
        color: look.fg,
    };
    let half = body.w / 2;
    let digits = diff.lines[0].len().max(diff.lines[1].len()).max(1).ilog10() as usize + 1;
    let number_w = if diff.hex {
        0
    } else {
        text.measure(&"0".repeat(digits), &mono).0 + pad
    };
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
    // No character is narrower than a third of the font's size.
    let fits = (half as f32 / (mono.px / 3.0).max(1.0)) as usize + 1;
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
fn wrap(lines: &[Line], text: &mut Text, style: &Style, width: u32) -> Vec<Line> {
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        if l.kind == Kind::Code || l.text.trim().is_empty() {
            out.push(Line {
                kind: l.kind,
                text: cut_line(&l.text.replace('\t', "    ")),
            });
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
        for piece in text.wrap(rest, style, inner, usize::MAX) {
            out.push(Line {
                kind: l.kind,
                text: format!("{indent}{piece}"),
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
        return Ok((Body::Lines { lines, cut }, None));
    }
    let encoding = match how {
        How::Text(Some(e)) => e,
        _ => Encoding::guess(&data, lang),
    };
    let text = encoding.decode(&data);
    let lines = text.lines().map(|l| cut_line(&l.replace('\t', "    "))).collect();
    let cut = size > MAX_TEXT;
    Ok((Body::Lines { lines, cut }, Some(encoding)))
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

    #[test]
    fn text_and_binary() {
        let dir = std::env::temp_dir().join(format!("amber-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let t = dir.join("a.txt");
        std::fs::write(&t, "one\n\ttwo\n").expect("write");
        match read(&t, How::Auto, Lang::En).expect("read").0 {
            Body::Lines { lines, cut } => {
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
