//! The Bluetooth popup a click on the Bluetooth widget opens: a switch for the adapter,
//! the connected and paired devices, then the ones found nearby. A click on a device
//! connects to it (pairing first when it is new); the connected one has a Disconnect
//! button, a paired one under the pointer a Forget button. The search for devices runs
//! while the popup is open.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use tiny_skia::Pixmap;

use crate::bluetooth::{BtState, Cmd, Control, Device, Phase};
use crate::tr::{Lang, Msg, tr};
use crate::wifi_popup::{circle, rounded, skia, with_alpha};

const PAD: u32 = 12;
const WIDTH: u32 = 340;
const HEAD: u32 = 36;
const GAP: u32 = 8;
const ROW: u32 = 44;
/// Rows shown; more scroll with the wheel.
const ROWS: usize = 6;
const FOOT: u32 = 30;
const BTN_W: u32 = 96;
const BTN_H: u32 = 28;
const SWITCH_W: u32 = 40;
const SWITCH_H: u32 = 22;
const ICON_W: u32 = 34;

/// What is under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Switch,
    /// A device's row (by object path).
    Device(String),
    /// The button of a device's row: Disconnect or Forget.
    Button(String),
    Settings,
}

/// What the shell does after a press or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    OpenSettings,
}

pub struct BtPopup {
    lang: Lang,
    state: BtState,
    control: Option<Control>,
    /// A Bluetooth settings program to offer at the bottom.
    has_settings: bool,
    hovered: Option<Spot>,
    top: usize,
}

impl BtPopup {
    /// The popup asks the thread to search for devices while it is open.
    pub fn new(lang: Lang, state: BtState, control: Option<Control>, has_settings: bool) -> Self {
        if let Some(c) = &control {
            c.send(Cmd::Scan(true));
        }
        Self {
            lang,
            state,
            control,
            has_settings,
            hovered: None,
            top: 0,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        let foot = if self.has_settings { GAP + FOOT } else { 0 };
        (WIDTH, PAD + HEAD + GAP + ROWS as u32 * ROW + foot + PAD)
    }

    fn send(&self, cmd: Cmd) {
        log::debug!("bluetooth popup: {cmd:?}");
        if let Some(c) = &self.control {
            c.send(cmd);
        }
    }

    fn list_top() -> u32 {
        PAD + HEAD + GAP
    }

    /// The devices shown (none while the adapter is off).
    fn devices(&self) -> &[Device] {
        if self.state.powered {
            &self.state.devices
        } else {
            &[]
        }
    }

    /// BlueZ's state; true when the popup shows something else now.
    pub fn set_state(&mut self, state: BtState) -> bool {
        if self.state == state {
            return false;
        }
        self.state = state;
        self.top = self.top.min(self.devices().len().saturating_sub(ROWS));
        true
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let inside = |l: u32, r: u32| (f64::from(l)..f64::from(r)).contains(&x);
        if (f64::from(PAD)..f64::from(PAD + HEAD)).contains(&y) {
            return (self.state.adapter && inside(WIDTH - PAD - SWITCH_W - 6, WIDTH - PAD))
                .then_some(Spot::Switch);
        }
        let top = f64::from(Self::list_top());
        let bottom = top + f64::from(ROW) * ROWS as f64;
        if (top..bottom).contains(&y) {
            if !inside(PAD, WIDTH - PAD) {
                return None;
            }
            let row = ((y - top) / f64::from(ROW)) as usize;
            let row_y = y - top - (row as u32 * ROW) as f64;
            let d = self.devices().get(self.top + row)?;
            let on_button = inside(WIDTH - PAD - BTN_W, WIDTH - PAD)
                && (f64::from((ROW - BTN_H) / 2)..f64::from((ROW + BTN_H) / 2)).contains(&row_y);
            return Some(if on_button && (d.connected || d.paired) {
                Spot::Button(d.path.clone())
            } else {
                Spot::Device(d.path.clone())
            });
        }
        let foot = bottom + f64::from(GAP);
        (self.has_settings && (foot..foot + f64::from(FOOT)).contains(&y) && inside(PAD, WIDTH - PAD))
            .then_some(Spot::Settings)
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// The wheel: rows down (positive) or up.
    pub fn scroll(&mut self, steps: i32) -> bool {
        let max = self.devices().len().saturating_sub(ROWS);
        let top = (self.top as i64 + i64::from(steps)).clamp(0, max as i64) as usize;
        let changed = top != self.top;
        self.top = top;
        changed
    }

    fn busy(&self) -> bool {
        matches!(self.state.phase, Phase::Connecting(_))
    }

    /// A press at (`x`, `y`).
    pub fn press(&mut self, x: f64, y: f64) -> Option<Press> {
        match self.spot_at(x, y)? {
            Spot::Switch => self.send(Cmd::Power(!self.state.powered)),
            Spot::Settings => return Some(Press::OpenSettings),
            Spot::Button(path) => {
                let d = self.devices().iter().find(|d| d.path == path)?;
                self.send(if d.connected {
                    Cmd::Disconnect(path)
                } else {
                    Cmd::Forget(path)
                });
            }
            Spot::Device(path) => {
                let d = self.devices().iter().find(|d| d.path == path)?;
                if !d.connected && !self.busy() {
                    self.send(Cmd::Connect(path));
                }
            }
        }
        None
    }

    /// The second line of a device's row, and whether it is a warning.
    fn status(&self, d: &Device) -> Option<(String, bool)> {
        let t = |m| tr(self.lang, m).to_string();
        match &self.state.phase {
            Phase::Connecting(p) if *p == d.path => {
                return Some((
                    t(if d.paired {
                        Msg::NetConnecting
                    } else {
                        Msg::BtPairing
                    }),
                    false,
                ));
            }
            Phase::Failed { path, pairing } if *path == d.path && !d.connected => {
                return Some((
                    t(if *pairing {
                        Msg::BtPairFailed
                    } else {
                        Msg::WifiFailed
                    }),
                    true,
                ));
            }
            _ => {}
        }
        if d.connected {
            let mut line = t(Msg::NetConnected);
            if let Some(b) = d.battery {
                line.push_str(&format!(" · {b}%"));
            }
            Some((line, false))
        } else if d.paired {
            Some((t(Msg::BtPaired), false))
        } else {
            None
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

        // Header: the title and the switch.
        let mid = px(PAD + HEAD / 2);
        text.draw(pm, "Bluetooth", &st, px(PAD + 4), mid - lh / 2, full);
        if self.state.adapter {
            let on = self.state.powered;
            let (x, y) = (s(WIDTH - PAD - SWITCH_W), s(PAD + (HEAD - SWITCH_H) / 2));
            let track = if on { accent } else { with_alpha(fg, 70) };
            let track = if self.hovered == Some(Spot::Switch) {
                with_alpha(track, 220)
            } else {
                track
            };
            rounded(pm, x, y, s(SWITCH_W), s(SWITCH_H), s(SWITCH_H) / 2.0, track);
            let r = s(SWITCH_H) / 2.0 - s(3);
            let cx = if on {
                x + s(SWITCH_W) - s(SWITCH_H) / 2.0
            } else {
                x + s(SWITCH_H) / 2.0
            };
            circle(pm, cx, y + s(SWITCH_H) / 2.0, r, with_alpha(bg, 255));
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

        // The list, or why there is none.
        let top = Self::list_top();
        let empty = if !self.state.read {
            Some(Msg::BtSearching)
        } else if !self.state.adapter {
            Some(Msg::BtNoAdapter)
        } else if !self.state.powered {
            Some(Msg::BtOff)
        } else if self.state.devices.is_empty() {
            Some(Msg::BtSearching)
        } else {
            None
        };
        if let Some(msg) = empty {
            let label = tr(self.lang, msg);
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
        for (row, d) in self.devices().iter().skip(self.top).take(ROWS).enumerate() {
            let y0 = top + row as u32 * ROW;
            let row_hovered = matches!(&self.hovered,
                Some(Spot::Device(p) | Spot::Button(p)) if *p == d.path);
            if row_hovered || d.connected {
                rounded(
                    pm,
                    s(PAD),
                    s(y0 + 2),
                    s(WIDTH - 2 * PAD),
                    s(ROW - 4),
                    s(6),
                    with_alpha(fg, if d.connected { 34 } else { 22 }),
                );
            }
            let icon = if d.connected { accent } else { with_alpha(fg, 200) };
            crate::widgets::bluetooth::rune(
                pm,
                s(PAD + ICON_W / 2),
                s(y0 + ROW / 2),
                s(ROW) * 0.42 / 12.0,
                skia(icon),
            );
            // Right side: Disconnect for the connected one, Forget for a paired one under
            // the pointer.
            let mut right = WIDTH - PAD - 8;
            let button = if d.connected {
                Some(Msg::WifiDisconnect)
            } else if d.paired && row_hovered {
                Some(Msg::BtForget)
            } else {
                None
            };
            if let Some(msg) = button {
                let on = self.hovered == Some(Spot::Button(d.path.clone()));
                right = WIDTH - PAD - BTN_W - 6;
                button_at(
                    text,
                    &small,
                    pm,
                    scale,
                    y0,
                    tr(self.lang, msg),
                    with_alpha(fg, if on { 60 } else { 32 }),
                );
            }
            let x = PAD + ICON_W + 4;
            let max_w = s(right - x) as u32;
            let name = text.ellipsize(&d.name, &st, max_w);
            match self.status(d) {
                Some((line, warn)) => {
                    let y = px(y0 + ROW / 2) - (lh + slh) / 2;
                    text.draw(pm, &name, &st, px(x), y, list_clip);
                    let line = text.ellipsize(&line, &small, max_w);
                    let style = if warn {
                        Style {
                            color: accent,
                            ..small
                        }
                    } else {
                        small
                    };
                    text.draw(pm, &line, &style, px(x), y + lh, list_clip);
                }
                None => text.draw(pm, &name, &st, px(x), px(y0 + ROW / 2) - lh / 2, list_clip),
            }
        }
        let rows = self.devices().len();
        if rows > ROWS {
            let track_h = s(ROW) * ROWS as f32;
            let h = track_h * ROWS as f32 / rows as f32;
            let y = s(top) + track_h * self.top as f32 / rows as f32;
            rounded(pm, s(WIDTH) - s(5), y, s(3), h, s(1) * 1.5, with_alpha(fg, 70));
        }

        if self.has_settings {
            let y = top + ROW * ROWS as u32 + GAP;
            let hovered = self.hovered == Some(Spot::Settings);
            rounded(
                pm,
                s(PAD),
                s(y),
                s(WIDTH - 2 * PAD),
                s(FOOT),
                s(6),
                with_alpha(fg, if hovered { 40 } else { 18 }),
            );
            let label = tr(self.lang, Msg::BtSettings);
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

impl Drop for BtPopup {
    fn drop(&mut self) {
        self.send(Cmd::Scan(false));
    }
}

/// A button at the right of row `y0`, filled with `fill`.
fn button_at(text: &mut Text, st: &Style, pm: &mut Pixmap, scale: f32, y0: u32, label: &str, fill: Color) {
    let s = |v: u32| v as f32 * scale;
    let (x, y) = (WIDTH - PAD - BTN_W, y0 + (ROW - BTN_H) / 2);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(path: &str, paired: bool, connected: bool) -> Device {
        Device {
            path: path.into(),
            name: path.into(),
            icon: String::new(),
            paired,
            connected,
            battery: None,
        }
    }

    fn popup() -> BtPopup {
        BtPopup::new(
            Lang::En,
            BtState {
                read: true,
                adapter: true,
                powered: true,
                devices: vec![
                    dev("/a", true, true),
                    dev("/b", true, false),
                    dev("/c", false, false),
                ],
                phase: Phase::Idle,
            },
            None,
            true,
        )
    }

    fn row_y(row: u32) -> f64 {
        f64::from(BtPopup::list_top() + row * ROW + ROW / 2)
    }

    #[test]
    fn spots() {
        let p = popup();
        let (x, bx) = (f64::from(WIDTH / 2), f64::from(WIDTH - PAD - 10));
        assert_eq!(p.spot_at(x, row_y(0)), Some(Spot::Device("/a".into())));
        assert_eq!(p.spot_at(bx, row_y(0)), Some(Spot::Button("/a".into())));
        assert_eq!(p.spot_at(bx, row_y(1)), Some(Spot::Button("/b".into())));
        // A device found nearby has no button.
        assert_eq!(p.spot_at(bx, row_y(2)), Some(Spot::Device("/c".into())));
        assert_eq!(p.spot_at(x, row_y(3)), None);
        assert_eq!(p.spot_at(bx, f64::from(PAD + HEAD / 2)), Some(Spot::Switch));
        let foot = BtPopup::list_top() + ROWS as u32 * ROW + GAP + FOOT / 2;
        assert_eq!(p.spot_at(x, f64::from(foot)), Some(Spot::Settings));
    }

    #[test]
    fn off_shows_no_devices() {
        let mut p = popup();
        let mut st = p.state.clone();
        st.powered = false;
        assert!(p.set_state(st));
        assert_eq!(p.spot_at(f64::from(WIDTH / 2), row_y(0)), None);
    }

    #[test]
    fn statuses() {
        let mut p = popup();
        let mut st = p.state.clone();
        st.devices[0].battery = Some(80);
        st.phase = Phase::Failed {
            path: "/c".into(),
            pairing: true,
        };
        p.set_state(st);
        assert_eq!(
            p.status(&p.state.devices[0].clone()),
            Some(("Connected · 80%".into(), false))
        );
        assert_eq!(
            p.status(&p.state.devices[1].clone()),
            Some(("Paired".into(), false))
        );
        assert!(
            p.status(&p.state.devices[2].clone())
                .is_some_and(|(_, warn)| warn)
        );
    }
}
