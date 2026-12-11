//! The volume popup a left click on the volume widget opens: a mute button, a slider
//! with the level in percent, and the mixer (pavucontrol) when it is installed. The
//! slider follows the pointer while the button is held; the wheel changes the level.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

use crate::tr::{Lang, Msg, tr};
use crate::volume::VolState;

const PAD: u32 = 14;
const WIDTH: u32 = 300;
/// The mute button (square) and the slider row.
const ROW: u32 = 36;
const GAP: u32 = 10;
const MIXER_H: u32 = 30;
/// Room for "100%" right of the slider.
const PERCENT_W: u32 = 52;
const TRACK_H: f32 = 6.0;
const KNOB_R: f32 = 8.0;

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Mute,
    Slider,
    Mixer,
}

/// What a press asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    ToggleMute,
    /// Set the level to this percent (the slider was pressed).
    Set(u32),
    OpenMixer,
}

pub struct VolumePopup {
    lang: Lang,
    state: VolState,
    has_mixer: bool,
    hovered: Option<Spot>,
    /// The level shown while the slider is dragged (the server's answer comes later).
    dragging: Option<u32>,
}

impl VolumePopup {
    pub fn new(lang: Lang, state: VolState, has_mixer: bool) -> Self {
        Self {
            lang,
            state,
            has_mixer,
            hovered: None,
            dragging: None,
        }
    }

    /// Logical size.
    pub fn size(&self) -> (u32, u32) {
        let mixer = if self.has_mixer { GAP + MIXER_H } else { 0 };
        (WIDTH, PAD + ROW + mixer + PAD)
    }

    /// The slider track's left and right ends (logical x).
    fn track() -> (f64, f64) {
        let left = PAD + ROW + 12;
        let right = WIDTH - PAD - PERCENT_W;
        (
            f64::from(left) + f64::from(KNOB_R),
            f64::from(right) - f64::from(KNOB_R),
        )
    }

    /// The level (0-100 %) at logical `x`.
    pub fn level_at(x: f64) -> u32 {
        let (l, r) = Self::track();
        (((x - l) / (r - l)).clamp(0.0, 1.0) * 100.0).round() as u32
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let row = f64::from(PAD)..f64::from(PAD + ROW);
        if row.contains(&y) {
            if (f64::from(PAD)..f64::from(PAD + ROW)).contains(&x) {
                return Some(Spot::Mute);
            }
            let (l, r) = Self::track();
            if (l - f64::from(KNOB_R) * 1.5..=r + f64::from(KNOB_R) * 1.5).contains(&x) {
                return Some(Spot::Slider);
            }
            return None;
        }
        let top = f64::from(PAD + ROW + GAP);
        (self.has_mixer
            && (top..top + f64::from(MIXER_H)).contains(&y)
            && (f64::from(PAD)..f64::from(WIDTH - PAD)).contains(&x))
        .then_some(Spot::Mixer)
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// The server's state; true when the popup shows something else now.
    pub fn set_state(&mut self, state: VolState) -> bool {
        let changed = self.state != state;
        self.state = state;
        changed && self.dragging.is_none()
    }

    #[cfg(test)]
    pub fn is_dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// A press at (`x`, `y`).
    pub fn press(&mut self, x: f64, y: f64) -> Option<Press> {
        match self.spot_at(x, y)? {
            Spot::Mute => Some(Press::ToggleMute),
            Spot::Mixer => Some(Press::OpenMixer),
            Spot::Slider => {
                let level = Self::level_at(x);
                self.dragging = Some(level);
                Some(Press::Set(level))
            }
        }
    }

    /// The pointer moved to `x` with the slider held: the new level, if it changed.
    pub fn drag(&mut self, x: f64) -> Option<u32> {
        let old = self.dragging?;
        let level = Self::level_at(x);
        (level != old).then(|| {
            self.dragging = Some(level);
            level
        })
    }

    /// The button went up: the slider shows the server's level again.
    pub fn release(&mut self) -> bool {
        self.dragging.take().is_some()
    }

    pub fn draw(&self, text: &mut Text, theme: &Theme, pm: &mut Pixmap, scale: f32) {
        let s = |v: f32| v * scale;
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
        let accent = theme.accent;
        let muted = self.state.muted;
        let level = self.dragging.or(self.state.level).unwrap_or(0).min(100);

        // Mute button: a speaker, crossed out when muted.
        if self.hovered == Some(Spot::Mute) || muted {
            rounded(
                pm,
                s(PAD as f32),
                s(PAD as f32),
                s(ROW as f32),
                s(ROW as f32),
                s(6.0),
                with_alpha(accent, if muted { 90 } else { 60 }),
            );
        }
        let u = s(ROW as f32) * 0.5 / 12.0;
        let (cx, cy) = (s((PAD + ROW / 2) as f32), s((PAD + ROW / 2) as f32));
        let icon = if muted { with_alpha(fg, 140) } else { fg };
        crate::widgets::volume::speaker(pm, cx + 1.5 * u, cy, u, skia(icon));
        if muted {
            crate::widgets::volume::cross(pm, cx + 5.0 * u, cy, u, skia(accent));
        } else {
            crate::widgets::volume::wave(pm, cx + 1.5 * u, cy, 3.5 * u, u, skia(icon));
        }

        // Slider: the track, the filled part, the knob.
        let (l, r) = Self::track();
        let mid = s((PAD + ROW / 2) as f32);
        let (l, r) = (s(l as f32), s(r as f32));
        let at = l + (r - l) * level as f32 / 100.0;
        rounded(
            pm,
            l,
            mid - s(TRACK_H) / 2.0,
            r - l,
            s(TRACK_H),
            s(TRACK_H) / 2.0,
            with_alpha(fg, 50),
        );
        let fill_c = if muted { with_alpha(fg, 110) } else { accent };
        rounded(
            pm,
            l,
            mid - s(TRACK_H) / 2.0,
            (at - l).max(s(TRACK_H)),
            s(TRACK_H),
            s(TRACK_H) / 2.0,
            fill_c,
        );
        let grow = if self.hovered == Some(Spot::Slider) || self.dragging.is_some() {
            1.15
        } else {
            1.0
        };
        circle(pm, at, mid, s(KNOB_R) * grow, fill_c);
        circle(pm, at, mid, s(KNOB_R) * grow * 0.45, with_alpha(bg, 255));

        // The level in percent.
        let st = Style {
            font: &theme.font,
            px: theme.font_size.get() as f32 * scale,
            color: fg,
        };
        let label = format!("{level}%");
        let (tw, th) = text.measure(&label, &st);
        let x = px(WIDTH - PAD) - tw as i32;
        let y = px(PAD + ROW / 2) - th as i32 / 2;
        text.draw(pm, &label, &st, x, y, full);

        // The mixer.
        if self.has_mixer {
            let top = PAD + ROW + GAP;
            let hovered = self.hovered == Some(Spot::Mixer);
            rounded(
                pm,
                s(PAD as f32),
                s(top as f32),
                s((WIDTH - 2 * PAD) as f32),
                s(MIXER_H as f32),
                s(6.0),
                with_alpha(fg, if hovered { 40 } else { 18 }),
            );
            let label = tr(self.lang, Msg::SoundMixer);
            let (tw, _) = text.measure(label, &st);
            let lh = line_height(theme.font_size.get() as f32 * scale) as i32;
            let x = px(WIDTH / 2) - tw as i32 / 2;
            let y = px(top + MIXER_H / 2) - lh / 2;
            text.draw(pm, label, &st, x, y, full);
        }
    }
}

fn with_alpha(c: Color, a: u8) -> Color {
    Color { a, ..c }
}

fn skia(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

fn rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

fn circle(pm: &mut Pixmap, x: f32, y: f32, r: f32, c: Color) {
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn popup(mixer: bool) -> VolumePopup {
        VolumePopup::new(
            Lang::En,
            VolState {
                level: Some(40),
                muted: false,
            },
            mixer,
        )
    }

    #[test]
    fn slider_levels() {
        let (l, r) = VolumePopup::track();
        assert_eq!(VolumePopup::level_at(l), 0);
        assert_eq!(VolumePopup::level_at(r), 100);
        assert_eq!(VolumePopup::level_at((l + r) / 2.0), 50);
        // Beyond the ends stays within 0-100.
        assert_eq!(VolumePopup::level_at(0.0), 0);
        assert_eq!(VolumePopup::level_at(1000.0), 100);
    }

    #[test]
    fn press_drag_release() {
        let mut p = popup(true);
        let y = f64::from(PAD + ROW / 2);
        assert_eq!(p.press(f64::from(PAD + 4), y), Some(Press::ToggleMute));
        let (l, r) = VolumePopup::track();
        assert_eq!(p.press(r, y), Some(Press::Set(100)));
        assert!(p.is_dragging());
        // The server's old level does not move the slider while it is held.
        assert!(!p.set_state(VolState {
            level: Some(41),
            muted: false
        }));
        assert_eq!(p.drag(l), Some(0));
        assert_eq!(p.drag(l - 30.0), None);
        assert!(p.release());
        let mixer_y = f64::from(PAD + ROW + GAP + MIXER_H / 2);
        assert_eq!(p.press(f64::from(WIDTH / 2), mixer_y), Some(Press::OpenMixer));
        // Without the mixer the popup is shorter and has no such spot.
        let p = popup(false);
        assert!(p.size().1 < popup(true).size().1);
        assert_eq!(p.spot_at(f64::from(WIDTH / 2), mixer_y), None);
    }
}
