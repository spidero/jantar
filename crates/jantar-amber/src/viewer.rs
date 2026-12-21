//! F3: a file shown over the whole window, read-only. Text in a fixed-width font,
//! other files as hex, pictures fitted to the window. Only the start of a big file is
//! read: the viewer is for a quick look, not for logs of gigabytes.
//!
//! A Lua plugin with `preview = true` may show a file its own way (Markdown as text with
//! headings, JSON indented): lines with styles, wrapped to the window. Tab switches
//! between the plugin's view and the file as it is.

use std::io::Read;
use std::path::{Path, PathBuf};

use jantar_config::Lang;
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::draw::{Look, fill, mix};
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
    pub fn open(path: &Path) -> Self {
        let size = path.metadata().map(|m| m.len()).unwrap_or(0);
        let body = if is_picture(path) {
            Body::Loading
        } else {
            match read(path) {
                Ok(body) => body,
                Err(e) => Body::Error(e.to_string()),
            }
        };
        Self {
            path: path.to_path_buf(),
            size,
            body,
            top: 0,
            preview: None,
            raw: false,
        }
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
        let mut title = format!("{name} · {}", tr::size(lang, self.size));
        if let Some(p) = self.plugin_view() {
            title += &format!(" · {}", p.title);
        } else if let Body::Picture(p) = &self.body {
            title += &format!(" · {}×{}", p.width(), p.height());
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
        if self.preview.as_ref().is_some_and(|p| p.lines.is_some()) {
            line = format!("{line} · {}", tr(lang, Msg::ViewerTab));
        }
        if let Some(note) = note.filter(|_| self.plugin_view().is_none()) {
            line = format!("{note} · {line}");
        }
        let len = self.len();
        let has_lines = self.plugin_view().is_some() || matches!(self.body, Body::Lines { .. });
        if has_lines && len > 0 {
            let end = (self.top + rows).min(len);
            line = format!("{}–{} / {} · {line}", self.top + 1, end, len);
        }
        text.draw(pm, &line, &ss, pad as i32, ty, full);
    }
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

/// Text as lines, anything else (a NUL in its start) as hex.
fn read(path: &Path) -> std::io::Result<Body> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut data = Vec::new();
    file.take(MAX_TEXT).read_to_end(&mut data)?;
    let binary = data.iter().take(8192).any(|&b| b == 0);
    if binary {
        let cut = size > MAX_HEX;
        data.truncate(MAX_HEX as usize);
        return Ok(Body::Lines {
            lines: hex(&data),
            cut,
        });
    }
    let text = String::from_utf8_lossy(&data);
    let lines = text.lines().map(|l| cut_line(&l.replace('\t', "    "))).collect();
    Ok(Body::Lines {
        lines,
        cut: size > MAX_TEXT,
    })
}

/// 16 bytes a line: offset, bytes, printable characters.
fn hex(data: &[u8]) -> Vec<String> {
    data.chunks(16)
        .enumerate()
        .map(|(i, chunk)| {
            let mut line = format!("{:08x}  ", i * 16);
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
    let img = image::open(path).map_err(|e| e.to_string())?;
    let img = if img.width() > MAX_PICTURE || img.height() > MAX_PICTURE {
        img.thumbnail(MAX_PICTURE, MAX_PICTURE)
    } else {
        img
    };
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
    fn hex_lines() {
        let lines = hex(b"Hello\0world, and more bytes");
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
        match read(&t).expect("read") {
            Body::Lines { lines, cut } => {
                assert_eq!(lines, vec!["one", "    two"]);
                assert!(!cut);
            }
            _ => panic!("not text"),
        }
        let b = dir.join("b.bin");
        std::fs::write(&b, [0u8, 1, 2, 3]).expect("write");
        match read(&b).expect("read") {
            Body::Lines { lines, .. } => assert!(lines[0].starts_with("00000000  00 01 02 03")),
            _ => panic!("not hex"),
        }
        assert!(is_picture(Path::new("x.JPG")) && !is_picture(Path::new("x.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
