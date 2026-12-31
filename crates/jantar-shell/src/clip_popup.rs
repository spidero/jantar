//! The clipboard history popup a click on the clipboard widget opens: the texts and
//! pictures copied last, newest first, one row each (the first line, and how many more
//! there are; a small picture with its size). A
//! click on a row makes it the clipboard again; its × takes it out of the history;
//! "Clear" empties the history.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{PathBuilder, Pixmap, Stroke, Transform};

use std::sync::Arc;

use crate::clipboard::{Entry, Image, MAX, preview};
use crate::tr::{Lang, Msg, tr};
use crate::wifi_popup::{circle, rounded, skia, with_alpha};

const PAD: u32 = 12;
const WIDTH: u32 = 380;
const HEAD: u32 = 36;
const GAP: u32 = 8;
const ROW: u32 = 38;
const BTN_W: u32 = 96;
const BTN_H: u32 = 26;
/// The round × of a row.
const X_SIZE: u32 = 24;
/// The place of a row's small picture.
const THUMB_W: u32 = 60;
/// Characters of a row's first line kept before it is cut (the drawing cuts it to fit).
const PREVIEW: usize = 200;

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Row(usize),
    Remove(usize),
    Clear,
}

/// What the shell does after a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Entry `i` becomes the clipboard; the popup goes.
    Use(usize),
    /// Entry `i` out of the history.
    Remove(usize),
    /// The history emptied.
    Clear,
}

/// What a row shows.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    /// The first line, and how many more there are.
    Text(String, usize),
    Image(Arc<Image>),
}

pub struct ClipPopup {
    lang: Lang,
    rows: Vec<Row>,
    /// Rows the popup has room for (from the list it opened with).
    room: usize,
    hovered: Option<Spot>,
}

impl ClipPopup {
    pub fn new(lang: Lang, history: &[Entry]) -> Self {
        Self {
            lang,
            room: history.len().clamp(1, MAX),
            rows: rows_of(history),
            hovered: None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (WIDTH, PAD + HEAD + GAP + self.room as u32 * ROW + PAD)
    }

    const fn list_top() -> u32 {
        PAD + HEAD + GAP
    }

    /// The history now; true when the popup shows something else.
    pub fn set(&mut self, history: &[Entry]) -> bool {
        let rows = rows_of(history);
        if rows == self.rows {
            return false;
        }
        self.rows = rows;
        true
    }

    fn clear_x() -> u32 {
        WIDTH - PAD - BTN_W
    }

    fn remove_x() -> u32 {
        WIDTH - PAD - 6 - X_SIZE
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let inside = |l: u32, r: u32, v: f64| (f64::from(l)..f64::from(r)).contains(&v);
        let head_btn = PAD + (HEAD - BTN_H) / 2;
        if !self.rows.is_empty()
            && inside(Self::clear_x(), Self::clear_x() + BTN_W, x)
            && inside(head_btn, head_btn + BTN_H, y)
        {
            return Some(Spot::Clear);
        }
        let top = f64::from(Self::list_top());
        if y < top || !inside(PAD, WIDTH - PAD, x) {
            return None;
        }
        let row = ((y - top) / f64::from(ROW)) as usize;
        if row >= self.room || row >= self.rows.len() {
            return None;
        }
        let row_y = y - top - f64::from(row as u32 * ROW);
        let on_x = inside((ROW - X_SIZE) / 2, (ROW + X_SIZE) / 2, row_y)
            && inside(Self::remove_x(), Self::remove_x() + X_SIZE, x);
        Some(if on_x { Spot::Remove(row) } else { Spot::Row(row) })
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// A press at (`x`, `y`): what the shell is to do.
    pub fn press(&self, x: f64, y: f64) -> Option<Press> {
        Some(match self.spot_at(x, y)? {
            Spot::Row(i) => Press::Use(i),
            Spot::Remove(i) => Press::Remove(i),
            Spot::Clear => Press::Clear,
        })
    }

    pub fn draw(&self, text: &mut Text, theme: &Theme, pm: &mut Pixmap, scale: f32) {
        let s = |v: u32| v as f32 * scale;
        let px = |v: u32| (v as f32 * scale).round() as i32;
        let bg = theme.background;
        pm.fill(tiny_skia::Color::from_rgba8(bg.r, bg.g, bg.b, 255));
        let full = Rect {
            x: 0,
            y: 0,
            w: pm.width(),
            h: pm.height(),
        };
        let fg = theme.foreground;
        let size = theme.font_size.get() as f32 * scale;
        let st = Style {
            font: &theme.font,
            px: size,
            color: fg,
        };
        let small = Style {
            font: &theme.font,
            px: size * 0.85,
            color: with_alpha(fg, 160),
        };
        let lh = line_height(size) as i32;
        let slh = line_height(size * 0.85) as i32;

        // Header: the title and Clear.
        let mid = px(PAD + HEAD / 2);
        text.draw(
            pm,
            tr(self.lang, Msg::ClipTitle),
            &st,
            px(PAD + 4),
            mid - lh / 2,
            full,
        );
        if !self.rows.is_empty() {
            let on = self.hovered == Some(Spot::Clear);
            let y = PAD + (HEAD - BTN_H) / 2;
            rounded(
                pm,
                s(Self::clear_x()),
                s(y),
                s(BTN_W),
                s(BTN_H),
                s(BTN_H) / 2.0,
                with_alpha(fg, if on { 60 } else { 32 }),
            );
            let label_style = Style {
                color: Color { a: 255, ..fg },
                ..small
            };
            let label = text.ellipsize(tr(self.lang, Msg::ClipClear), &label_style, s(BTN_W - 12) as u32);
            let (tw, th) = text.measure(&label, &label_style);
            text.draw(
                pm,
                &label,
                &label_style,
                px(Self::clear_x() + BTN_W / 2) - tw as i32 / 2,
                px(y + BTN_H / 2) - th as i32 / 2,
                full,
            );
        }
        rounded(
            pm,
            s(PAD),
            s(PAD + HEAD + GAP / 2),
            s(WIDTH - 2 * PAD),
            scale.max(1.0),
            0.0,
            with_alpha(fg, 30),
        );

        let top = Self::list_top();
        if self.rows.is_empty() {
            let label = tr(self.lang, Msg::ClipEmpty);
            let (tw, _) = text.measure(label, &small);
            let y = px(top + ROW * self.room as u32 / 2) - slh / 2;
            text.draw(pm, label, &small, px(WIDTH / 2) - tw as i32 / 2, y, full);
        }
        for (row, shown) in self.rows.iter().take(self.room).enumerate() {
            let y0 = top + row as u32 * ROW;
            let hovered = matches!(self.hovered, Some(Spot::Row(i) | Spot::Remove(i)) if i == row);
            if hovered {
                rounded(
                    pm,
                    s(PAD),
                    s(y0 + 2),
                    s(WIDTH - 2 * PAD),
                    s(ROW - 4),
                    s(6),
                    with_alpha(fg, 22),
                );
                let on = self.hovered == Some(Spot::Remove(row));
                remove_button(pm, scale, y0, with_alpha(fg, if on { 60 } else { 32 }), fg);
            }
            let x = PAD + 8;
            let right = Self::remove_x() - 6;
            let (line, more) = match shown {
                Row::Text(line, more) => (line, more),
                Row::Image(image) => {
                    let label = format!(
                        "{}×{} · {}",
                        image.width,
                        image.height,
                        crate::disks::human_size(image.bytes.len() as u64)
                    );
                    draw_picture(
                        pm,
                        &image.preview,
                        (s(x), s(y0 + 4)),
                        (s(THUMB_W), s(ROW - 8)),
                        scale,
                    );
                    let x = x + THUMB_W + 10;
                    let label = text.ellipsize(&label, &small, s(right.saturating_sub(x)) as u32);
                    text.draw(pm, &label, &small, px(x), px(y0 + ROW / 2) - slh / 2, full);
                    continue;
                }
            };
            let more_label = (*more > 0).then(|| format!("+{more}"));
            let more_w = more_label
                .as_ref()
                .map_or(0, |m| text.measure(m, &small).0 + px(8).max(0) as u32);
            let max_w = (s(right.saturating_sub(x)) as u32).saturating_sub(more_w);
            let shown = text.ellipsize(line, &st, max_w);
            let y = px(y0 + ROW / 2) - lh / 2;
            text.draw(pm, &shown, &st, px(x), y, full);
            if let Some(m) = more_label {
                let (tw, _) = text.measure(&shown, &st);
                text.draw(
                    pm,
                    &m,
                    &small,
                    px(x) + tw as i32 + px(8),
                    px(y0 + ROW / 2) - slh / 2,
                    full,
                );
            }
        }
    }
}

fn rows_of(history: &[Entry]) -> Vec<Row> {
    let row = |e: &Entry| match e {
        Entry::Text(t) => {
            let (line, more) = preview(t, PREVIEW);
            Row::Text(line, more)
        }
        Entry::Image(i) => Row::Image(i.clone()),
    };
    history.iter().map(row).collect()
}

/// `picture` fitted into `room` at `at` (a small one is not made larger than its pixels
/// at the scale), centered.
fn draw_picture(pm: &mut Pixmap, picture: &Pixmap, at: (f32, f32), room: (f32, f32), scale: f32) {
    let (w, h) = (picture.width() as f32, picture.height() as f32);
    let k = (room.0 / w).min(room.1 / h).min(scale);
    let (x, y) = (at.0 + (room.0 - w * k) / 2.0, at.1 + (room.1 - h * k) / 2.0);
    let paint = tiny_skia::PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..tiny_skia::PixmapPaint::default()
    };
    let place = Transform::from_row(k, 0.0, 0.0, k, x, y);
    pm.draw_pixmap(0, 0, picture.as_ref(), &paint, place, None);
}

/// The round × of row `y0`.
fn remove_button(pm: &mut Pixmap, scale: f32, y0: u32, fill: Color, fg: Color) {
    let s = |v: u32| v as f32 * scale;
    let r = s(X_SIZE) / 2.0;
    let (cx, cy) = (s(ClipPopup::remove_x()) + r, s(y0 + ROW / 2));
    circle(pm, cx, cy, r, fill);
    let u = r * 0.36;
    let mut pb = PathBuilder::new();
    pb.move_to(cx - u, cy - u);
    pb.line_to(cx + u, cy + u);
    pb.move_to(cx + u, cy - u);
    pb.line_to(cx - u, cy + u);
    if let Some(path) = pb.finish() {
        let paint = crate::widgets::paint(skia(Color { a: 255, ..fg }));
        let stroke = Stroke {
            width: (1.6 * scale).max(1.0),
            line_cap: tiny_skia::LineCap::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_y(row: u32) -> f64 {
        f64::from(ClipPopup::list_top() + row * ROW + ROW / 2)
    }

    #[test]
    fn spots() {
        let history = ["one\ntwo", "three"].map(|t| Entry::Text(t.into()));
        let mut p = ClipPopup::new(Lang::En, &history);
        assert_eq!(p.size().1, PAD + HEAD + GAP + 2 * ROW + PAD);
        let x = f64::from(PAD + 30);
        let remove = f64::from(ClipPopup::remove_x() + X_SIZE / 2);
        let clear = (f64::from(ClipPopup::clear_x() + 10), f64::from(PAD + HEAD / 2));
        assert_eq!(p.press(x, row_y(0)), Some(Press::Use(0)));
        assert_eq!(p.press(remove, row_y(1)), Some(Press::Remove(1)));
        assert_eq!(p.press(clear.0, clear.1), Some(Press::Clear));
        assert_eq!(p.press(x, row_y(2)), None);
        // Fewer entries: the rows below are empty; none: no Clear.
        assert!(p.set(&history[1..]));
        assert!(!p.set(&history[1..]));
        assert_eq!(p.press(x, row_y(1)), None);
        assert!(p.set(&[]));
        assert_eq!(p.press(clear.0, clear.1), None);
        assert_eq!(p.press(x, row_y(0)), None);
        assert_eq!(p.rows, Vec::new());
        assert_eq!(
            ClipPopup::new(Lang::En, &[]).size().1,
            PAD + HEAD + GAP + ROW + PAD
        );
    }
}
