//! The removable disks popup a click on the disks widget opens: one row per file system
//! with its name, size and free space. A click on a row mounts it (unless it is) and
//! opens it in the file manager; the row's buttons unmount it (when it is mounted) and
//! eject its drive (unmount all, then power it off: safe to pull out). "Write image…" in
//! the header writes a disk image to a stick; while it runs, the stick's rows show how
//! far it got and have no buttons.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{FillRule, PathBuilder, Pixmap, Transform};

use crate::disks::{Cmd, Control, Disk, human_size};
use crate::tr::{Lang, Msg, tr};
use crate::wifi_popup::{circle, rounded, skia, with_alpha};

const PAD: u32 = 12;
const WIDTH: u32 = 360;
const HEAD: u32 = 36;
const GAP: u32 = 8;
const ROW: u32 = 48;
/// At most this many rows are shown; more scroll with the wheel.
const MAX_ROWS: usize = 5;
const BTN_W: u32 = 92;
const BTN_H: u32 = 28;
const ICON_W: u32 = 34;
/// The header's "Write image…" button.
const WRITE_W: u32 = 150;

/// What is under the pointer (by block device).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Row(String),
    Unmount(String),
    Eject(String),
    WriteImage,
}

/// What the shell does after a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// A disk is being opened: the popup can go.
    Close,
    /// "Write image…": the popup goes, a file chooser comes.
    WriteImage,
}

pub struct DisksPopup {
    lang: Lang,
    disks: Vec<Disk>,
    control: Option<Control>,
    /// Rows the popup has room for (from the list it opened with).
    rows: usize,
    hovered: Option<Spot>,
    /// The disk an Unmount or Eject was asked for, until the list changes or it fails.
    pending: Option<String>,
    top: usize,
    /// An image being written: to this drive, so far.
    flash: Option<(String, crate::flash::Progress)>,
}

impl DisksPopup {
    /// The popup asks the thread to read the list again (free space changes quietly).
    pub fn new(lang: Lang, disks: Vec<Disk>, control: Option<Control>) -> Self {
        if let Some(c) = &control {
            c.send(Cmd::Refresh);
        }
        Self {
            lang,
            rows: disks.len().clamp(1, MAX_ROWS),
            disks,
            control,
            hovered: None,
            pending: None,
            top: 0,
            flash: None,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (WIDTH, PAD + HEAD + GAP + self.rows as u32 * ROW + PAD)
    }

    fn send(&self, cmd: Cmd) {
        log::debug!("disks popup: {cmd:?}");
        if let Some(c) = &self.control {
            c.send(cmd);
        }
    }

    const fn list_top() -> u32 {
        PAD + HEAD + GAP
    }

    /// The disks now; true when the popup shows something else.
    pub fn set_disks(&mut self, disks: Vec<Disk>) -> bool {
        if self.disks == disks {
            return false;
        }
        self.disks = disks;
        self.pending = None;
        self.top = self.top.min(self.disks.len().saturating_sub(self.rows));
        true
    }

    /// The image being written now (None: none); true when the popup shows something else.
    pub fn set_flash(&mut self, flash: Option<(String, crate::flash::Progress)>) -> bool {
        let changed = self.flash != flash;
        self.flash = flash;
        changed
    }

    fn flashing(&self, d: &Disk) -> bool {
        self.flash.as_ref().is_some_and(|(drive, _)| *drive == d.drive)
    }

    fn write_x() -> u32 {
        WIDTH - PAD - WRITE_W
    }

    /// The header's button, from the top of the popup.
    fn write_y() -> u32 {
        PAD + (HEAD - BTN_H) / 2
    }

    /// An Unmount or Eject failed (the shell shows why): the row is usable again.
    pub fn failed(&mut self) -> bool {
        self.pending.take().is_some()
    }

    fn eject_x() -> u32 {
        WIDTH - PAD - 6 - BTN_H
    }

    fn unmount_x() -> u32 {
        Self::eject_x() - 6 - BTN_W
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let inside = |l: u32, r: u32| (f64::from(l)..f64::from(r)).contains(&x);
        if self.flash.is_none()
            && inside(Self::write_x(), WIDTH - PAD)
            && (f64::from(Self::write_y())..f64::from(Self::write_y() + BTN_H)).contains(&y)
        {
            return Some(Spot::WriteImage);
        }
        let top = f64::from(Self::list_top());
        let bottom = top + f64::from(ROW) * self.rows as f64;
        if !(top..bottom).contains(&y) || !inside(PAD, WIDTH - PAD) {
            return None;
        }
        let row = ((y - top) / f64::from(ROW)) as usize;
        let row_y = y - top - f64::from(row as u32 * ROW);
        let d = self.disks.get(self.top + row)?;
        if self.flashing(d) {
            // Its file systems are being overwritten: nothing to open or eject.
            return None;
        }
        let on_buttons = (f64::from((ROW - BTN_H) / 2)..f64::from((ROW + BTN_H) / 2)).contains(&row_y);
        let block = d.block.clone();
        Some(
            if on_buttons && inside(Self::eject_x(), Self::eject_x() + BTN_H) {
                Spot::Eject(block)
            } else if on_buttons
                && d.mounted.is_some()
                && inside(Self::unmount_x(), Self::unmount_x() + BTN_W)
            {
                Spot::Unmount(block)
            } else {
                Spot::Row(block)
            },
        )
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// The wheel: rows down (positive) or up.
    pub fn scroll(&mut self, steps: i32) -> bool {
        let max = self.disks.len().saturating_sub(self.rows);
        let top = (self.top as i64 + i64::from(steps)).clamp(0, max as i64) as usize;
        let changed = top != self.top;
        self.top = top;
        changed
    }

    /// A press at (`x`, `y`); true in the answer's first place when it shows something else.
    pub fn press(&mut self, x: f64, y: f64) -> (bool, Option<Press>) {
        let Some(spot) = self.spot_at(x, y) else {
            return (false, None);
        };
        match spot {
            Spot::WriteImage => return (false, Some(Press::WriteImage)),
            Spot::Row(block) => {
                self.send(Cmd::Open(block));
                return (false, Some(Press::Close));
            }
            Spot::Unmount(block) => {
                self.send(Cmd::Unmount(block.clone()));
                self.pending = Some(block);
            }
            Spot::Eject(block) => {
                let Some(d) = self.disks.iter().find(|d| d.block == block) else {
                    return (false, None);
                };
                self.send(Cmd::Eject(d.drive.clone()));
                self.pending = Some(block);
            }
        }
        (true, None)
    }

    /// The second line of a disk's row: its size, and free space or "not mounted".
    fn status(&self, d: &Disk) -> String {
        if self.pending.as_deref() == Some(d.block.as_str()) {
            return tr(self.lang, Msg::DiskWorking).to_string();
        }
        if let Some((drive, p)) = &self.flash
            && *drive == d.drive
        {
            let what = match p.stage {
                crate::flash::Stage::Writing => Msg::FlashWritingShort,
                crate::flash::Stage::Checking => Msg::FlashCheckingShort,
            };
            return format!("{} {}%", tr(self.lang, what), p.percent());
        }
        let size = human_size(d.size);
        match (&d.mounted, d.free) {
            (Some(_), Some(free)) => {
                format!("{size} · {} {}", human_size(free), tr(self.lang, Msg::DiskFree))
            }
            (Some(_), None) => size,
            (None, _) => format!("{size} · {}", tr(self.lang, Msg::DiskNotMounted)),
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

        // Header.
        let mid = px(PAD + HEAD / 2);
        text.draw(
            pm,
            tr(self.lang, Msg::DisksTitle),
            &st,
            px(PAD + 4),
            mid - lh / 2,
            full,
        );
        if self.flash.is_none() {
            let on = self.hovered == Some(Spot::WriteImage);
            let (x, y) = (Self::write_x(), Self::write_y());
            rounded(
                pm,
                s(x),
                s(y),
                s(WRITE_W),
                s(BTN_H),
                s(BTN_H) / 2.0,
                with_alpha(accent, if on { 120 } else { 60 }),
            );
            let label = text.ellipsize(tr(self.lang, Msg::FlashButton), &small, s(WRITE_W - 16) as u32);
            let label_style = Style {
                color: Color {
                    a: 255,
                    ..small.color
                },
                ..small
            };
            let (tw, _) = text.measure(&label, &label_style);
            text.draw(
                pm,
                &label,
                &label_style,
                px(x + WRITE_W / 2) - tw as i32 / 2,
                px(y + BTN_H / 2) - slh / 2,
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
        if self.disks.is_empty() {
            let label = tr(self.lang, Msg::DisksNone);
            let (tw, _) = text.measure(label, &small);
            let y = px(top + ROW * self.rows as u32 / 2) - slh / 2;
            text.draw(pm, label, &small, px(WIDTH / 2) - tw as i32 / 2, y, full);
        }
        let list_clip = Rect {
            x: 0,
            y: px(top) as u32,
            w: pm.width(),
            h: (s(ROW) * self.rows as f32) as u32,
        };
        for (row, d) in self.disks.iter().skip(self.top).take(self.rows).enumerate() {
            let y0 = top + row as u32 * ROW;
            let spot_of = |s: &Spot| match s {
                Spot::Row(b) | Spot::Unmount(b) | Spot::Eject(b) => b == &d.block,
                Spot::WriteImage => false,
            };
            let row_hovered = self.hovered.as_ref().is_some_and(spot_of);
            if row_hovered {
                rounded(
                    pm,
                    s(PAD),
                    s(y0 + 2),
                    s(WIDTH - 2 * PAD),
                    s(ROW - 4),
                    s(6),
                    with_alpha(fg, 22),
                );
            }
            let icon = if d.mounted.is_some() {
                accent
            } else {
                with_alpha(fg, 200)
            };
            crate::widgets::disks::stick(
                pm,
                s(PAD + ICON_W / 2),
                s(y0 + ROW / 2),
                s(ROW) * 0.42 / 12.0,
                skia(icon),
            );
            let busy = self.pending.as_deref() == Some(d.block.as_str()) || self.flashing(d);
            // The buttons: Eject always, Unmount while it is mounted.
            let mut right = Self::eject_x() - 6;
            if !busy {
                let on = self.hovered == Some(Spot::Eject(d.block.clone()));
                eject_button(pm, scale, y0, with_alpha(fg, if on { 60 } else { 32 }), fg);
                if d.mounted.is_some() {
                    let on = self.hovered == Some(Spot::Unmount(d.block.clone()));
                    right = Self::unmount_x() - 6;
                    button_at(
                        text,
                        &small,
                        pm,
                        scale,
                        (Self::unmount_x(), y0),
                        tr(self.lang, Msg::DiskUnmount),
                        with_alpha(fg, if on { 60 } else { 32 }),
                    );
                }
            }
            let x = PAD + ICON_W + 4;
            let max_w = s(right.saturating_sub(x)) as u32;
            let name = text.ellipsize(&d.name, &st, max_w);
            let y = px(y0 + ROW / 2) - (lh + slh) / 2;
            text.draw(pm, &name, &st, px(x), y, list_clip);
            let line = text.ellipsize(&self.status(d), &small, max_w);
            text.draw(pm, &line, &small, px(x), y + lh, list_clip);
        }
        let rows = self.disks.len();
        if rows > self.rows {
            let track_h = s(ROW) * self.rows as f32;
            let h = track_h * self.rows as f32 / rows as f32;
            let y = s(top) + track_h * self.top as f32 / rows as f32;
            rounded(pm, s(WIDTH) - s(5), y, s(3), h, s(1) * 1.5, with_alpha(fg, 70));
        }
    }
}

/// A button with `label` at (`x`, the middle of row `y0`), filled with `fill`.
fn button_at(
    text: &mut Text,
    st: &Style,
    pm: &mut Pixmap,
    scale: f32,
    (x, y0): (u32, u32),
    label: &str,
    fill: Color,
) {
    let s = |v: u32| v as f32 * scale;
    let y = y0 + (ROW - BTN_H) / 2;
    rounded(pm, s(x), s(y), s(BTN_W), s(BTN_H), s(BTN_H) / 2.0, fill);
    let style = Style {
        color: Color { a: 255, ..st.color },
        ..*st
    };
    let label = text.ellipsize(label, &style, s(BTN_W - 12) as u32);
    let (tw, th) = text.measure(&label, &style);
    let full = Rect {
        x: 0,
        y: 0,
        w: pm.width(),
        h: pm.height(),
    };
    let lx = s(x + BTN_W / 2).round() as i32 - tw as i32 / 2;
    let ly = s(y + BTN_H / 2).round() as i32 - th as i32 / 2;
    text.draw(pm, &label, &style, lx, ly, full);
}

/// The round Eject button of row `y0`: the eject sign (a triangle over a bar).
fn eject_button(pm: &mut Pixmap, scale: f32, y0: u32, fill: Color, fg: Color) {
    let s = |v: u32| v as f32 * scale;
    let r = s(BTN_H) / 2.0;
    let (cx, cy) = (s(DisksPopup::eject_x()) + r, s(y0 + ROW / 2));
    circle(pm, cx, cy, r, fill);
    let u = r / 6.0;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - 3.2 * u);
    pb.line_to(cx + 3.2 * u, cy + 0.6 * u);
    pb.line_to(cx - 3.2 * u, cy + 0.6 * u);
    pb.close();
    if let Some(bar) = tiny_skia::Rect::from_ltrb(cx - 3.2 * u, cy + 1.8 * u, cx + 3.2 * u, cy + 3.0 * u) {
        pb.push_rect(bar);
    }
    if let Some(path) = pb.finish() {
        let paint = crate::widgets::paint(skia(Color { a: 255, ..fg }));
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(block: &str, mounted: bool) -> Disk {
        Disk {
            block: block.into(),
            drive: format!("/drive{block}"),
            name: block.into(),
            size: 16_000_000_000,
            drive_size: 16_000_000_000,
            mounted: mounted.then(|| format!("/media/u{block}")),
            free: mounted.then_some(3_200_000_000),
        }
    }

    fn popup() -> DisksPopup {
        DisksPopup::new(Lang::En, vec![disk("/a", true), disk("/b", false)], None)
    }

    fn row_y(row: u32) -> f64 {
        f64::from(DisksPopup::list_top() + row * ROW + ROW / 2)
    }

    #[test]
    fn spots() {
        let p = popup();
        let x = f64::from(PAD + ICON_W + 20);
        let eject = f64::from(DisksPopup::eject_x() + BTN_H / 2);
        let unmount = f64::from(DisksPopup::unmount_x() + BTN_W / 2);
        assert_eq!(p.spot_at(x, row_y(0)), Some(Spot::Row("/a".into())));
        assert_eq!(p.spot_at(eject, row_y(0)), Some(Spot::Eject("/a".into())));
        assert_eq!(p.spot_at(unmount, row_y(0)), Some(Spot::Unmount("/a".into())));
        // Not mounted: no Unmount button, the row opens it.
        assert_eq!(p.spot_at(unmount, row_y(1)), Some(Spot::Row("/b".into())));
        assert_eq!(p.spot_at(eject, row_y(1)), Some(Spot::Eject("/b".into())));
        assert_eq!(p.spot_at(x, row_y(2)), None);
        assert_eq!(p.size().1, PAD + HEAD + GAP + 2 * ROW + PAD);
    }

    #[test]
    fn statuses() {
        let mut p = popup();
        assert_eq!(p.status(&disk("/a", true)), "16 GB · 3.2 GB free");
        assert_eq!(p.status(&disk("/b", false)), "16 GB · not mounted");
        let eject = f64::from(DisksPopup::eject_x() + BTN_H / 2);
        assert_eq!(p.press(eject, row_y(1)), (true, None));
        assert_eq!(p.status(&disk("/b", false)), "Please wait…");
        // A new list ends the wait; so does a failure.
        assert!(p.set_disks(vec![disk("/a", true)]));
        assert_eq!(p.status(&disk("/b", false)), "16 GB · not mounted");
        assert_eq!(
            p.press(f64::from(PAD + ICON_W + 20), row_y(0)),
            (false, Some(Press::Close))
        );
    }
}
