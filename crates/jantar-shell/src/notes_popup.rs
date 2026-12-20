//! The notification history and the popup the bell widget opens: a switch for "do not
//! disturb", the notifications received (newest first, kept in memory only) with a ×
//! under the pointer, and "Clear all" at the bottom.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use jantar_config::time::ZonedDateTime;
use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{LineCap, PathBuilder, Pixmap, Stroke, Transform};

use crate::notifications::Note;
use crate::tr::{Lang, Msg, tr};
use crate::wifi_popup::{circle, rounded, skia, with_alpha};

const PAD: u32 = 12;
const WIDTH: u32 = 360;
const HEAD: u32 = 36;
const GAP: u32 = 8;
const ROW: u32 = 66;
/// Rows shown; more scroll with the wheel.
const ROWS: usize = 5;
const FOOT: u32 = 30;
const SWITCH_W: u32 = 40;
const SWITCH_H: u32 = 22;
/// The × of a row under the pointer.
const CROSS: u32 = 22;

/// A notification in the history.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub when: ZonedDateTime,
}

/// The history and "do not disturb", shared by the bell widgets and the popup.
#[derive(Debug, Default)]
pub struct NoteLog {
    /// Newest first.
    pub entries: VecDeque<Entry>,
    /// Received since the popup was last opened.
    pub unread: usize,
    pub quiet: bool,
}

pub type Log = Rc<RefCell<NoteLog>>;

impl NoteLog {
    /// Keep `note` (at most `max` notifications); a notification replacing an earlier one
    /// takes its place and is not counted again.
    pub fn add(&mut self, note: &Note, max: usize) {
        if note.transient || max == 0 {
            return;
        }
        let entry = Entry {
            id: note.id,
            app: note.app.clone(),
            summary: note.summary.clone(),
            body: note.body.clone(),
            when: jantar_config::time::now(),
        };
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == note.id) {
            *e = entry;
            return;
        }
        self.entries.push_front(entry);
        self.unread += 1;
        self.trim(max);
    }

    pub fn trim(&mut self, max: usize) {
        self.entries.truncate(max);
        self.unread = self.unread.min(self.entries.len());
    }
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Quiet,
    /// A row (index in the history).
    Row(usize),
    /// The × of a row.
    Remove(usize),
    Clear,
}

/// What the shell does after a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Turn "do not disturb" on or off (the shell saves it).
    Quiet(bool),
    /// The history changed: the bells are drawn again.
    Changed,
}

pub struct NotesPopup {
    lang: Lang,
    log: Log,
    hovered: Option<Spot>,
    top: usize,
}

impl NotesPopup {
    /// Opening the popup marks every notification read.
    pub fn new(lang: Lang, log: Log) -> Self {
        log.borrow_mut().unread = 0;
        Self {
            lang,
            log,
            hovered: None,
            top: 0,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (WIDTH, PAD + HEAD + GAP + ROWS as u32 * ROW + GAP + FOOT + PAD)
    }

    fn list_top() -> u32 {
        PAD + HEAD + GAP
    }

    fn len(&self) -> usize {
        self.log.borrow().entries.len()
    }

    /// The history changed while the popup is open; true when it shows something else.
    pub fn refresh(&mut self) -> bool {
        self.log.borrow_mut().unread = 0;
        self.top = self.top.min(self.len().saturating_sub(ROWS));
        true
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let inside = |l: u32, r: u32| (f64::from(l)..f64::from(r)).contains(&x);
        if (f64::from(PAD)..f64::from(PAD + HEAD)).contains(&y) {
            return inside(WIDTH - PAD - SWITCH_W - 6, WIDTH - PAD).then_some(Spot::Quiet);
        }
        let top = f64::from(Self::list_top());
        let bottom = top + f64::from(ROW) * ROWS as f64;
        if (top..bottom).contains(&y) {
            if !inside(PAD, WIDTH - PAD) {
                return None;
            }
            let row = ((y - top) / f64::from(ROW)) as usize;
            let index = self.top + row;
            if index >= self.len() {
                return None;
            }
            let row_y = y - top - f64::from(row as u32 * ROW);
            let on_cross = inside(WIDTH - PAD - CROSS - 6, WIDTH - PAD)
                && (f64::from(6)..f64::from(6 + CROSS)).contains(&row_y);
            return Some(if on_cross {
                Spot::Remove(index)
            } else {
                Spot::Row(index)
            });
        }
        let foot = bottom + f64::from(GAP);
        (self.len() > 0 && (foot..foot + f64::from(FOOT)).contains(&y) && inside(PAD, WIDTH - PAD))
            .then_some(Spot::Clear)
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// The wheel: rows down (positive) or up.
    pub fn scroll(&mut self, steps: i32) -> bool {
        let max = self.len().saturating_sub(ROWS);
        let top = (self.top as i64 + i64::from(steps)).clamp(0, max as i64) as usize;
        let changed = top != self.top;
        self.top = top;
        changed
    }

    /// A press at (`x`, `y`): true in the first place when the popup must be drawn again.
    pub fn press(&mut self, x: f64, y: f64) -> (bool, Option<Press>) {
        match self.spot_at(x, y) {
            Some(Spot::Quiet) => {
                let quiet = !self.log.borrow().quiet;
                self.log.borrow_mut().quiet = quiet;
                (true, Some(Press::Quiet(quiet)))
            }
            Some(Spot::Remove(i)) => {
                self.log.borrow_mut().entries.remove(i);
                self.top = self.top.min(self.len().saturating_sub(ROWS));
                self.hovered = self.spot_at(x, y);
                (true, Some(Press::Changed))
            }
            Some(Spot::Clear) => {
                self.log.borrow_mut().entries.clear();
                self.top = 0;
                self.hovered = None;
                (true, Some(Press::Changed))
            }
            Some(Spot::Row(_)) | None => (false, None),
        }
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
        let (fg, accent) = (theme.foreground, theme.accent);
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
        let log = self.log.borrow();

        // Header: the title, "Do not disturb" and its switch.
        let mid = px(PAD + HEAD / 2);
        let quiet_label = tr(self.lang, Msg::NotesQuiet);
        let (qw, _) = text.measure(quiet_label, &small);
        let switch_x = s(WIDTH - PAD - SWITCH_W);
        let quiet_x = switch_x as i32 - px(8) - qw as i32;
        text.draw(pm, quiet_label, &small, quiet_x, mid - slh / 2, full);
        let title_w = (quiet_x - px(PAD + 4) - px(8)).max(0) as u32;
        let title = text.ellipsize(tr(self.lang, Msg::NotesTitle), &st, title_w);
        text.draw(pm, &title, &st, px(PAD + 4), mid - lh / 2, full);
        let on = log.quiet;
        let y = s(PAD + (HEAD - SWITCH_H) / 2);
        let track = if on { accent } else { with_alpha(fg, 70) };
        let track = if self.hovered == Some(Spot::Quiet) {
            with_alpha(track, 220)
        } else {
            track
        };
        rounded(
            pm,
            switch_x,
            y,
            s(SWITCH_W),
            s(SWITCH_H),
            s(SWITCH_H) / 2.0,
            track,
        );
        let r = s(SWITCH_H) / 2.0 - s(3);
        let cx = if on {
            switch_x + s(SWITCH_W) - s(SWITCH_H) / 2.0
        } else {
            switch_x + s(SWITCH_H) / 2.0
        };
        circle(pm, cx, y + s(SWITCH_H) / 2.0, r, with_alpha(bg, 255));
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
        if log.entries.is_empty() {
            let label = tr(self.lang, Msg::NotesEmpty);
            let (tw, _) = text.measure(label, &small);
            let y = px(top + ROW * ROWS as u32 / 2) - slh / 2;
            text.draw(pm, label, &small, px(WIDTH / 2) - tw as i32 / 2, y, full);
        }
        let list_clip = Rect {
            x: 0,
            y: px(top) as u32,
            w: pm.width(),
            h: (s(ROW) * ROWS as f32) as u32,
        };
        let today = jantar_config::time::today();
        for (row, e) in log.entries.iter().enumerate().skip(self.top).take(ROWS) {
            let y0 = top + (row - self.top) as u32 * ROW;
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
                let (cx, cy) = (s(WIDTH - PAD - 6 - CROSS / 2), s(y0 + 6 + CROSS / 2));
                if on {
                    circle(pm, cx, cy, s(CROSS) / 2.0, with_alpha(fg, 40));
                }
                cross(pm, cx, cy, s(CROSS) * 0.18, scale, with_alpha(fg, 200));
            }
            let x = PAD + 8;
            let right = WIDTH - PAD - 8 - if hovered { CROSS + 6 } else { 0 };
            let max_w = s(right - x) as u32;
            let when = if e.when.date() == today {
                e.when.strftime("%H:%M").to_string()
            } else {
                e.when.strftime("%d.%m. %H:%M").to_string()
            };
            let head = if e.app.is_empty() {
                when
            } else {
                format!("{} · {when}", e.app)
            };
            let lines = [
                (text.ellipsize(&head, &small, max_w), small, slh),
                (text.ellipsize(&e.summary, &st, max_w), st, lh),
                (
                    text.ellipsize(e.body.lines().next().unwrap_or(""), &small, max_w),
                    small,
                    slh,
                ),
            ];
            let used: i32 = lines
                .iter()
                .filter(|(l, ..)| !l.is_empty())
                .map(|(.., h)| *h)
                .sum();
            let mut y = px(y0 + ROW / 2) - used / 2;
            for (line, style, h) in &lines {
                if !line.is_empty() {
                    text.draw(pm, line, style, px(x), y, list_clip);
                    y += h;
                }
            }
            if row + 1 < log.entries.len() && row + 1 < self.top + ROWS && !hovered {
                rounded(
                    pm,
                    s(PAD + 8),
                    s(y0 + ROW) - scale.max(1.0) / 2.0,
                    s(WIDTH - 2 * PAD - 16),
                    scale.max(1.0),
                    0.0,
                    with_alpha(fg, 18),
                );
            }
        }
        let rows = log.entries.len();
        if rows > ROWS {
            let track_h = s(ROW) * ROWS as f32;
            let h = track_h * ROWS as f32 / rows as f32;
            let y = s(top) + track_h * self.top as f32 / rows as f32;
            rounded(pm, s(WIDTH) - s(5), y, s(3), h, s(1) * 1.5, with_alpha(fg, 70));
        }

        if rows > 0 {
            let y = top + ROW * ROWS as u32 + GAP;
            let hovered = self.hovered == Some(Spot::Clear);
            rounded(
                pm,
                s(PAD),
                s(y),
                s(WIDTH - 2 * PAD),
                s(FOOT),
                s(6),
                with_alpha(fg, if hovered { 40 } else { 18 }),
            );
            let label = tr(self.lang, Msg::NotesClear);
            let (tw, _) = text.measure(label, &st);
            text.draw(
                pm,
                label,
                &st,
                px(WIDTH / 2) - tw as i32 / 2,
                px(y + FOOT / 2) - lh / 2,
                full,
            );
        }
    }
}

/// An × centred at (`cx`, `cy`), `r` from the centre to a corner's end.
fn cross(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, scale: f32, c: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - r, cy - r);
    pb.line_to(cx + r, cy + r);
    pb.move_to(cx + r, cy - r);
    pb.line_to(cx - r, cy + r);
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width: 1.5 * scale,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(skia(c));
        paint.anti_alias = true;
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u32, transient: bool) -> Note {
        Note {
            id,
            app: "app".into(),
            summary: format!("note {id}"),
            body: String::new(),
            icon: None,
            image: None,
            actions: Vec::new(),
            timeout: None,
            critical: false,
            transient,
            progress: None,
        }
    }

    fn log(n: u32) -> Log {
        let log = Log::default();
        for id in 1..=n {
            log.borrow_mut().add(&note(id, false), 50);
        }
        log
    }

    #[test]
    fn history() {
        let mut l = NoteLog::default();
        for id in 1..=4 {
            l.add(&note(id, false), 3);
        }
        assert_eq!(l.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [4, 3, 2]);
        assert_eq!(l.unread, 3);
        // A replacement takes its place and is not new; a transient one is not kept.
        l.add(
            &Note {
                summary: "again".into(),
                ..note(3, false)
            },
            3,
        );
        l.add(&note(9, true), 3);
        assert_eq!(
            (l.entries[1].summary.as_str(), l.unread, l.entries.len()),
            ("again", 3, 3)
        );
        l.add(&note(5, false), 0);
        assert_eq!(l.entries.len(), 3);
    }

    #[test]
    fn spots_and_presses() {
        let log = log(7);
        let mut p = NotesPopup::new(Lang::En, log.clone());
        assert_eq!(log.borrow().unread, 0);
        let row = |r: u32| f64::from(NotesPopup::list_top() + r * ROW + ROW / 2);
        let x = f64::from(WIDTH / 2);
        assert_eq!(p.spot_at(x, row(0)), Some(Spot::Row(0)));
        let cross_x = f64::from(WIDTH - PAD - 6 - CROSS / 2);
        let cross_y = f64::from(NotesPopup::list_top() + ROW + 6 + CROSS / 2);
        assert_eq!(p.spot_at(cross_x, cross_y), Some(Spot::Remove(1)));
        assert_eq!(p.press(cross_x, cross_y), (true, Some(Press::Changed)));
        assert_eq!(log.borrow().entries.len(), 6);
        assert!(p.scroll(5));
        assert_eq!(p.spot_at(x, row(0)), Some(Spot::Row(1)));
        let quiet = (f64::from(WIDTH - PAD - 10), f64::from(PAD + HEAD / 2));
        assert_eq!(p.press(quiet.0, quiet.1), (true, Some(Press::Quiet(true))));
        assert!(log.borrow().quiet);
        let foot = f64::from(NotesPopup::list_top() + ROWS as u32 * ROW + GAP + FOOT / 2);
        assert_eq!(p.press(x, foot), (true, Some(Press::Changed)));
        assert!(log.borrow().entries.is_empty());
        assert_eq!(p.spot_at(x, foot), None);
        assert_eq!(p.spot_at(x, row(0)), None);
    }
}
