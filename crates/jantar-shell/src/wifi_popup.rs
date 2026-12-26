//! The Wi-Fi popup a left click on the network widget opens (when the computer has
//! Wi-Fi): a switch for Wi-Fi, the networks in range with their signal, and the
//! connection editor. A click on a network connects to it; a secured network not saved
//! yet first asks for its password in a field under it (Enter connects, Escape closes
//! the field). The connected network has a Disconnect button.
//!
//! Under it, NetworkManager's VPN connections, each with a switch; a click on one shows
//! its options (connect automatically, remove: a second press confirms). "Add from
//! file…" adds a WireGuard file. Without Wi-Fi the popup shows the connection in use and
//! the VPN part. On a low screen the lists have fewer rows.
//!
//! The popup holds the [`wifi::Control`] of the thread that talks to NetworkManager:
//! closing the popup stops the thread.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text, line_height};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, Keysym};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::network::{Kind, Link, NetState};
use crate::tr::{Lang, Msg, tr};
use crate::wifi::{Cmd, Control, Network, Phase, Security, Vpn, VpnLink, WifiState};

const PAD: u32 = 12;
const WIDTH: u32 = 340;
const HEAD: u32 = 36;
const GAP: u32 = 8;
const ROW: u32 = 44;
/// Rows shown when there is room; more scroll with the wheel.
const ROWS: usize = 7;
const FOOT: u32 = 30;
const BTN_W: u32 = 96;
const BTN_H: u32 = 28;
const SWITCH_W: u32 = 40;
const SWITCH_H: u32 = 22;
/// The signal icon's column.
const ICON_W: u32 = 34;
/// VPN rows under the Wi-Fi list, and without Wi-Fi.
const VPN_ROWS: usize = 3;
const VPN_ROWS_ALONE: usize = 6;
/// "Add from file…".
const ADD_W: u32 = 150;
const CHECK: u32 = 16;
/// WPA passwords are 8-63 characters.
const PSK_MIN: usize = 8;
const PSK_MAX: usize = 63;

/// What is under the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Switch,
    /// A network's row (by name).
    Network(String),
    Disconnect,
    Field,
    Connect,
    Editor,
    /// "Add from file…".
    AddVpn,
    /// A VPN's row, its switch, and its options (by settings path).
    Vpn(String),
    VpnSwitch(String),
    VpnAuto(String),
    VpnRemove(String),
}

/// What the shell does after a press or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Draw the popup again.
    Redraw,
    OpenEditor,
    /// Choose a WireGuard file to add.
    ImportVpn,
    Close,
}

/// One row of the VPN list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VpnEntry {
    Vpn(usize),
    /// The options under it.
    Options(usize),
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Network(usize),
    /// The password field under the network being connected to.
    Password,
}

pub struct WifiPopup {
    lang: Lang,
    state: WifiState,
    control: Option<Control>,
    has_editor: bool,
    /// The Wi-Fi part is shown (the computer has Wi-Fi).
    wifi: bool,
    /// The connection in use (shown without Wi-Fi).
    net: NetState,
    /// Rows of the networks and of the VPNs.
    rows: usize,
    vpn_rows: usize,
    /// The first VPN row shown.
    vpn_top: usize,
    /// The VPN whose options are open, and whether Remove was pressed once.
    vpn_open: Option<String>,
    remove_sure: bool,
    hovered: Option<Spot>,
    /// The first row shown.
    top: usize,
    /// The network whose password field is open, and what is typed.
    asking: Option<String>,
    password: String,
    /// A message under a network (e.g. it needs the connection editor).
    note: Option<(String, Msg)>,
}

impl WifiPopup {
    /// A popup at most `room` high (logical pixels), if it can be.
    pub fn new(
        lang: Lang,
        control: Option<Control>,
        has_editor: bool,
        wifi: bool,
        net: NetState,
        room: u32,
    ) -> Self {
        let mut popup = Self {
            lang,
            state: WifiState::default(),
            control,
            has_editor,
            wifi,
            net,
            rows: 0,
            vpn_rows: 0,
            vpn_top: 0,
            vpn_open: None,
            remove_sure: false,
            hovered: None,
            top: 0,
            asking: None,
            password: String::new(),
            note: None,
        };
        // Its size now is what is there without any row.
        let fit = (room.saturating_sub(popup.size().1) / ROW) as usize;
        (popup.rows, popup.vpn_rows) = if wifi {
            let all = fit.clamp(2, ROWS + VPN_ROWS);
            // Two show a VPN and its options.
            let vpn = if all < 5 { 1 } else { (all / 3).clamp(2, VPN_ROWS) };
            (all - vpn, vpn)
        } else {
            (0, fit.clamp(2, VPN_ROWS_ALONE))
        };
        popup
    }

    /// Logical size (it does not change with the list).
    pub fn size(&self) -> (u32, u32) {
        let editor = if self.has_editor { GAP + FOOT } else { 0 };
        (
            WIDTH,
            self.vpn_list_top() + self.vpn_rows as u32 * ROW + editor + PAD,
        )
    }

    /// The VPN header's top.
    fn vpn_head(&self) -> u32 {
        if self.wifi {
            Self::list_top() + self.rows as u32 * ROW + GAP
        } else {
            PAD + ROW + GAP
        }
    }

    fn vpn_list_top(&self) -> u32 {
        self.vpn_head() + HEAD + GAP
    }

    fn vpn_entries(&self) -> Vec<VpnEntry> {
        let mut list = Vec::with_capacity(self.state.vpns.len() + 1);
        for (i, v) in self.state.vpns.iter().enumerate() {
            list.push(VpnEntry::Vpn(i));
            if self.vpn_open.as_deref() == Some(v.path.as_str()) {
                list.push(VpnEntry::Options(i));
            }
        }
        list
    }

    /// The password field is open.
    #[cfg(test)]
    pub fn asking(&self) -> bool {
        self.asking.is_some()
    }

    fn send(&self, cmd: Cmd) {
        log::debug!(
            "wifi popup: {:?}",
            match &cmd {
                // Never log the password.
                Cmd::Connect { ssid, password } =>
                    format!("connect {ssid} (password: {})", password.is_some()),
                other => format!("{other:?}"),
            }
        );
        if let Some(c) = &self.control {
            c.send(cmd);
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let mut list = Vec::with_capacity(self.state.networks.len() + 1);
        for (i, n) in self.state.networks.iter().enumerate() {
            list.push(Entry::Network(i));
            if self.asking.as_deref() == Some(n.ssid.as_str()) {
                list.push(Entry::Password);
            }
        }
        list
    }

    fn list_top() -> u32 {
        PAD + HEAD + GAP
    }

    /// The connection in use; true when the popup shows something else now.
    pub fn set_net(&mut self, net: &NetState) -> bool {
        if self.net == *net {
            return false;
        }
        self.net = net.clone();
        !self.wifi
    }

    /// NetworkManager's state; true when the popup shows something else now.
    pub fn set_state(&mut self, state: WifiState) -> bool {
        if self.state == state {
            return false;
        }
        match &state.phase {
            // A wrong (or missing) password: ask for it again.
            Phase::Failed { ssid, password: true } if self.state.phase != state.phase => {
                self.asking = Some(ssid.clone());
                self.password.clear();
            }
            Phase::Connecting(ssid) if self.asking.as_deref() == Some(ssid.as_str()) => {
                self.asking = None;
                self.password.clear();
            }
            _ => {}
        }
        if self
            .asking
            .as_ref()
            .is_some_and(|a| !state.networks.iter().any(|n| &n.ssid == a))
        {
            self.asking = None;
            self.password.clear();
        }
        if self
            .vpn_open
            .as_ref()
            .is_some_and(|o| !state.vpns.iter().any(|v| &v.path == o))
        {
            self.vpn_open = None;
            self.remove_sure = false;
        }
        self.state = state;
        self.top = self.top.min(self.entries().len().saturating_sub(self.rows));
        self.vpn_top = self
            .vpn_top
            .min(self.vpn_entries().len().saturating_sub(self.vpn_rows));
        true
    }

    pub fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let inside = |l: u32, r: u32| (f64::from(l)..f64::from(r)).contains(&x);
        let head = f64::from(self.vpn_head());
        if (head..head + f64::from(HEAD)).contains(&y) {
            return (self.state.nm && inside(WIDTH - PAD - ADD_W, WIDTH - PAD)).then_some(Spot::AddVpn);
        }
        let vtop = f64::from(self.vpn_list_top());
        let vbottom = vtop + f64::from(ROW) * self.vpn_rows as f64;
        if (vtop..vbottom).contains(&y) {
            if !inside(PAD, WIDTH - PAD) {
                return None;
            }
            let row = ((y - vtop) / f64::from(ROW)) as usize;
            return match *self.vpn_entries().get(self.vpn_top + row)? {
                VpnEntry::Vpn(i) => {
                    let path = self.state.vpns[i].path.clone();
                    if inside(WIDTH - PAD - SWITCH_W - 10, WIDTH - PAD) {
                        Some(Spot::VpnSwitch(path))
                    } else {
                        Some(Spot::Vpn(path))
                    }
                }
                VpnEntry::Options(i) => {
                    let path = self.state.vpns[i].path.clone();
                    if inside(WIDTH - PAD - BTN_W, WIDTH - PAD) {
                        Some(Spot::VpnRemove(path))
                    } else if inside(PAD, WIDTH - PAD - BTN_W - 6) {
                        Some(Spot::VpnAuto(path))
                    } else {
                        None
                    }
                }
            };
        }
        let foot = vbottom + f64::from(GAP);
        if !self.wifi || y >= foot {
            return (self.has_editor
                && (foot..foot + f64::from(FOOT)).contains(&y)
                && inside(PAD, WIDTH - PAD))
            .then_some(Spot::Editor);
        }
        if (f64::from(PAD)..f64::from(PAD + HEAD)).contains(&y) {
            return (self.state.device && inside(WIDTH - PAD - SWITCH_W - 6, WIDTH - PAD))
                .then_some(Spot::Switch);
        }
        let top = f64::from(Self::list_top());
        let bottom = top + f64::from(ROW) * self.rows as f64;
        if (top..bottom).contains(&y) {
            if !inside(PAD, WIDTH - PAD) {
                return None;
            }
            let row = ((y - top) / f64::from(ROW)) as usize;
            let row_y = y - top - (row as u32 * ROW) as f64;
            let on_button = inside(WIDTH - PAD - BTN_W, WIDTH - PAD)
                && (f64::from((ROW - BTN_H) / 2)..f64::from((ROW + BTN_H) / 2)).contains(&row_y);
            return match self.entries().get(self.top + row)? {
                Entry::Network(i) => {
                    let n = &self.state.networks[*i];
                    if n.active && on_button {
                        Some(Spot::Disconnect)
                    } else {
                        Some(Spot::Network(n.ssid.clone()))
                    }
                }
                Entry::Password if on_button => Some(Spot::Connect),
                Entry::Password => Some(Spot::Field),
            };
        }
        None
    }

    /// Hover feedback; true when it changed.
    pub fn hover(&mut self, spot: Option<Spot>) -> bool {
        let changed = self.hovered != spot;
        self.hovered = spot;
        changed
    }

    /// The wheel at height `y`: rows down (positive) or up, in the list under it.
    pub fn scroll(&mut self, y: f64, steps: i32) -> bool {
        let vpn = !self.wifi || y >= f64::from(self.vpn_head());
        let (len, rows) = if vpn {
            (self.vpn_entries().len(), self.vpn_rows)
        } else {
            (self.entries().len(), self.rows)
        };
        let top = if vpn { &mut self.vpn_top } else { &mut self.top };
        let max = len.saturating_sub(rows);
        let new = (*top as i64 + i64::from(steps)).clamp(0, max as i64) as usize;
        let changed = new != *top;
        *top = new;
        changed
    }

    /// A press at (`x`, `y`).
    pub fn press(&mut self, x: f64, y: f64) -> Option<Press> {
        match self.spot_at(x, y)? {
            Spot::Switch => {
                self.asking = None;
                self.send(Cmd::Enable(!self.state.enabled));
                None
            }
            Spot::Disconnect => {
                self.send(Cmd::Disconnect);
                None
            }
            Spot::Editor => Some(Press::OpenEditor),
            Spot::Field => None,
            Spot::Connect => self.submit(),
            Spot::Network(ssid) => self.choose(&ssid),
            Spot::AddVpn => Some(Press::ImportVpn),
            Spot::Vpn(path) => {
                self.remove_sure = false;
                if self.vpn_open.as_deref() == Some(path.as_str()) {
                    self.vpn_open = None;
                } else {
                    self.vpn_open = Some(path.clone());
                    // Keep the options in sight.
                    let row = self
                        .vpn_entries()
                        .iter()
                        .position(|e| matches!(e, VpnEntry::Options(_)))
                        .unwrap_or(0);
                    if row >= self.vpn_top + self.vpn_rows {
                        self.vpn_top = row + 1 - self.vpn_rows;
                    }
                }
                Some(Press::Redraw)
            }
            Spot::VpnSwitch(path) => {
                let v = self.state.vpns.iter().find(|v| v.path == path)?;
                self.send(if v.link == VpnLink::Off {
                    Cmd::VpnUp(path)
                } else {
                    Cmd::VpnDown(path)
                });
                None
            }
            Spot::VpnAuto(path) => {
                let v = self.state.vpns.iter().find(|v| v.path == path)?;
                self.send(Cmd::VpnAuto(path, !v.auto));
                None
            }
            Spot::VpnRemove(path) => {
                if self.remove_sure {
                    self.remove_sure = false;
                    self.vpn_open = None;
                    self.send(Cmd::VpnRemove(path));
                } else {
                    self.remove_sure = true;
                }
                Some(Press::Redraw)
            }
        }
    }

    /// A click on network `ssid`.
    fn choose(&mut self, ssid: &str) -> Option<Press> {
        let n = self.state.networks.iter().find(|n| n.ssid == ssid)?.clone();
        self.note = None;
        if n.active {
            return None;
        }
        let wrong = matches!(&self.state.phase, Phase::Failed { ssid: s, password: true } if *s == n.ssid);
        if n.security == Security::Other && !n.saved {
            self.asking = None;
            self.note = Some((n.ssid, Msg::WifiEnterprise));
        } else if n.security.needs_password() && (!n.saved || wrong) {
            if self.asking.as_deref() == Some(ssid) {
                self.asking = None;
            } else {
                self.asking = Some(n.ssid);
                self.password.clear();
                // Keep the field in sight.
                let row = self
                    .entries()
                    .iter()
                    .position(|e| *e == Entry::Password)
                    .unwrap_or(0);
                if row >= self.top + self.rows {
                    self.top = row + 1 - self.rows;
                }
            }
        } else {
            self.asking = None;
            self.send(Cmd::Connect {
                ssid: n.ssid,
                password: None,
            });
        }
        Some(Press::Redraw)
    }

    /// Connect with the typed password (when it can be one).
    fn submit(&mut self) -> Option<Press> {
        let ssid = self.asking.clone()?;
        if self.password.chars().count() < PSK_MIN {
            return None;
        }
        let password = std::mem::take(&mut self.password);
        self.asking = None;
        self.send(Cmd::Connect {
            ssid,
            password: Some(password),
        });
        Some(Press::Redraw)
    }

    /// A key while the popup is open.
    pub fn key(&mut self, ev: &KeyEvent) -> Option<Press> {
        if self.asking.is_none() {
            return (ev.keysym == Keysym::Escape).then_some(Press::Close);
        }
        match ev.keysym {
            Keysym::Escape => {
                self.asking = None;
                self.password.clear();
            }
            Keysym::Return | Keysym::KP_Enter => return self.submit(),
            Keysym::BackSpace => {
                self.password.pop()?;
            }
            _ => {
                let typed: Vec<char> = ev
                    .utf8
                    .as_deref()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect();
                if typed.is_empty() || self.password.chars().count() + typed.len() > PSK_MAX {
                    return None;
                }
                self.password.extend(typed);
            }
        }
        Some(Press::Redraw)
    }

    /// The second line of a network's row, and whether it is a warning.
    fn status(&self, n: &Network) -> Option<(&'static str, bool)> {
        let lang = self.lang;
        if let Some((ssid, msg)) = &self.note
            && *ssid == n.ssid
        {
            return Some((tr(lang, *msg), true));
        }
        match &self.state.phase {
            Phase::Connecting(s) if *s == n.ssid => return Some((tr(lang, Msg::NetConnecting), false)),
            Phase::Failed { ssid, password } if *ssid == n.ssid => {
                let msg = if *password {
                    Msg::WifiWrongPassword
                } else {
                    Msg::WifiFailed
                };
                return Some((tr(lang, msg), true));
            }
            _ => {}
        }
        if n.active {
            Some((tr(lang, Msg::NetConnected), false))
        } else if n.saved {
            Some((tr(lang, Msg::WifiSaved), false))
        } else {
            None
        }
    }

    /// The second line of a VPN's row, and whether it is a warning.
    fn vpn_status(&self, v: &Vpn) -> Option<(&'static str, bool)> {
        let lang = self.lang;
        match v.link {
            VpnLink::On => Some((tr(lang, Msg::NetConnected), false)),
            VpnLink::Connecting => Some((tr(lang, Msg::NetConnecting), false)),
            VpnLink::Off if self.state.vpn_failed.as_deref() == Some(v.path.as_str()) => {
                Some((tr(lang, Msg::WifiFailed), true))
            }
            VpnLink::Off if v.auto => Some((tr(lang, Msg::VpnAuto), false)),
            VpnLink::Off => None,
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
        let fg = theme.foreground;
        let size = theme.font_size.get() as f32 * scale;
        let st = Style {
            font: &theme.font,
            px: size,
            color: fg,
        };
        let lh = line_height(size) as i32;

        if self.wifi {
            self.draw_wifi(text, theme, pm, scale);
        } else {
            let (name, link) = net_lines(self.lang, &self.net);
            let small = Style {
                px: size * 0.85,
                color: with_alpha(fg, 160),
                ..st
            };
            let slh = line_height(size * 0.85) as i32;
            let mut y = px(PAD + ROW / 2) - (lh + slh) / 2;
            if let Some(name) = name {
                let name = text.ellipsize(&name, &st, s(WIDTH - 2 * PAD - 8) as u32);
                text.draw(pm, &name, &st, px(PAD + 4), y, full);
                y += lh;
            } else {
                y += lh / 2;
            }
            text.draw(pm, link, &small, px(PAD + 4), y, full);
        }
        self.draw_vpn(text, theme, pm, scale);

        // The connection editor.
        if self.has_editor {
            let y = self.vpn_list_top() + ROW * self.vpn_rows as u32 + GAP;
            let hovered = self.hovered == Some(Spot::Editor);
            rounded(
                pm,
                s(PAD),
                s(y),
                s(WIDTH - 2 * PAD),
                s(FOOT),
                s(6),
                with_alpha(fg, if hovered { 40 } else { 18 }),
            );
            let label = tr(self.lang, Msg::NetEdit);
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

    /// The Wi-Fi part: header with the switch, the networks.
    fn draw_wifi(&self, text: &mut Text, theme: &Theme, pm: &mut Pixmap, scale: f32) {
        let s = |v: u32| v as f32 * scale;
        let px = |v: u32| (v as f32 * scale).round() as i32;
        let bg = theme.background;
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
        text.draw(pm, "Wi‑Fi", &st, px(PAD + 4), mid - lh / 2, full);
        if self.state.device {
            let on = self.state.enabled;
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
        let line_y = s(PAD + HEAD + GAP / 2);
        rounded(
            pm,
            s(PAD),
            line_y,
            s(WIDTH - 2 * PAD),
            scale.max(1.0),
            0.0,
            with_alpha(fg, 30),
        );

        // The list, or why there is none.
        let top = Self::list_top();
        let empty = if !self.state.read {
            Some(Msg::WifiSearching)
        } else if !self.state.device {
            Some(Msg::WifiNoDevice)
        } else if !self.state.enabled {
            Some(Msg::WifiOff)
        } else if self.state.networks.is_empty() {
            Some(Msg::WifiSearching)
        } else {
            None
        };
        if let Some(msg) = empty {
            let label = tr(self.lang, msg);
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
        for (row, entry) in self.entries().iter().skip(self.top).take(self.rows).enumerate() {
            let y0 = top + row as u32 * ROW;
            match entry {
                Entry::Network(i) => {
                    let n = &self.state.networks[*i];
                    let hovered = self.hovered.as_ref() == Some(&Spot::Network(n.ssid.clone()));
                    let open = self.asking.as_deref() == Some(n.ssid.as_str());
                    if hovered || open || n.active {
                        let a = if n.active { 34 } else { 22 };
                        rounded(
                            pm,
                            s(PAD),
                            s(y0 + 2),
                            s(WIDTH - 2 * PAD),
                            s(ROW - 4),
                            s(6),
                            with_alpha(fg, a),
                        );
                    }
                    // Signal.
                    let u = s(ROW) * 0.42 / 12.0;
                    let on = if n.active { accent } else { fg };
                    crate::widgets::network::wifi(
                        pm,
                        s(PAD + ICON_W / 2),
                        s(y0 + ROW / 2) - 1.5 * u,
                        u,
                        n.strength,
                        skia(on),
                        skia(with_alpha(fg, 60)),
                    );
                    // Right side: Disconnect, or the lock of a secured network.
                    let mut right = WIDTH - PAD - 8;
                    if n.active {
                        let b = self.hovered == Some(Spot::Disconnect);
                        right = WIDTH - PAD - BTN_W - 6;
                        self.button(
                            text,
                            &small,
                            pm,
                            scale,
                            y0,
                            Msg::WifiDisconnect,
                            with_alpha(fg, if b { 60 } else { 32 }),
                        );
                    } else if n.security != Security::Open {
                        lock(
                            pm,
                            s(WIDTH - PAD - 14),
                            s(y0 + ROW / 2),
                            scale,
                            with_alpha(fg, 150),
                        );
                        right = WIDTH - PAD - 26;
                    }
                    let x = PAD + ICON_W + 4;
                    let max_w = (s(right - x)) as u32;
                    let name = text.ellipsize(&n.ssid, &st, max_w);
                    match self.status(n) {
                        Some((line, warn)) => {
                            let both = lh + slh;
                            let y = px(y0 + ROW / 2) - both / 2;
                            text.draw(pm, &name, &st, px(x), y, list_clip);
                            let line = text.ellipsize(line, &small, max_w);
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
                Entry::Password => {
                    let x = PAD + ICON_W + 4;
                    let fw = WIDTH - PAD - BTN_W - 6 - x;
                    let fy = y0 + (ROW - BTN_H) / 2;
                    rounded(pm, s(x), s(fy), s(fw), s(BTN_H), s(5), with_alpha(fg, 24));
                    stroke_rounded(pm, s(x), s(fy), s(fw), s(BTN_H), s(5), scale, accent);
                    let ty = px(fy + BTN_H / 2) - lh / 2;
                    let typed = self.password.chars().count();
                    let caret_x = if typed == 0 {
                        text.draw(
                            pm,
                            tr(self.lang, Msg::WifiPassword),
                            &small,
                            px(x + 8),
                            ty + (lh - slh) / 2,
                            list_clip,
                        );
                        px(x + 8)
                    } else {
                        let dots: String = "•".repeat(typed);
                        let dots = text.ellipsize(&dots, &st, s(fw - 20) as u32);
                        text.draw(pm, &dots, &st, px(x + 8), ty, list_clip);
                        px(x + 8) + text.measure(&dots, &st).0 as i32 + 1
                    };
                    rounded(
                        pm,
                        caret_x as f32,
                        s(fy + 6),
                        scale.max(1.0),
                        s(BTN_H - 12),
                        0.0,
                        fg,
                    );
                    let hovered = self.hovered == Some(Spot::Connect);
                    let ready = typed >= PSK_MIN;
                    let fill = match (ready, hovered) {
                        (true, true) => accent,
                        (true, false) => with_alpha(accent, 220),
                        (false, _) => with_alpha(fg, 32),
                    };
                    self.button(text, &small, pm, scale, y0, Msg::WifiConnect, fill);
                }
            }
        }
        // A sign of more rows above or below: a thin bar at the edge.
        let rows = self.entries().len();
        if rows > self.rows {
            let track_h = s(ROW) * self.rows as f32;
            let h = track_h * self.rows as f32 / rows as f32;
            let y = s(top) + track_h * self.top as f32 / rows as f32;
            rounded(pm, s(WIDTH) - s(5), y, s(3), h, s(1) * 1.5, with_alpha(fg, 70));
        }
    }

    /// The VPN part: header with "Add from file…", the connections.
    fn draw_vpn(&self, text: &mut Text, theme: &Theme, pm: &mut Pixmap, scale: f32) {
        let s = |v: u32| v as f32 * scale;
        let px = |v: u32| (v as f32 * scale).round() as i32;
        let bg = theme.background;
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
        let head = self.vpn_head();
        let mid = px(head + HEAD / 2);
        text.draw(
            pm,
            tr(self.lang, Msg::NetVpn),
            &st,
            px(PAD + 4),
            mid - lh / 2,
            full,
        );
        if self.state.nm {
            let hovered = self.hovered == Some(Spot::AddVpn);
            let (x, y) = (WIDTH - PAD - ADD_W, head + (HEAD - BTN_H) / 2);
            rounded(
                pm,
                s(x),
                s(y),
                s(ADD_W),
                s(BTN_H),
                s(BTN_H) / 2.0,
                with_alpha(fg, if hovered { 60 } else { 32 }),
            );
            let style = Style {
                color: Color {
                    a: 255,
                    ..small.color
                },
                ..small
            };
            let label = text.ellipsize(tr(self.lang, Msg::VpnAdd), &style, s(ADD_W - 12) as u32);
            let (tw, th) = text.measure(&label, &style);
            text.draw(
                pm,
                &label,
                &style,
                px(x + ADD_W / 2) - tw as i32 / 2,
                px(y + BTN_H / 2) - th as i32 / 2,
                full,
            );
        }
        rounded(
            pm,
            s(PAD),
            s(head + HEAD + GAP / 2),
            s(WIDTH - 2 * PAD),
            scale.max(1.0),
            0.0,
            with_alpha(fg, 30),
        );

        let top = self.vpn_list_top();
        let rows = self.vpn_rows;
        if self.state.read && self.state.vpns.is_empty() {
            let label = text.ellipsize(tr(self.lang, Msg::VpnEmpty), &small, s(WIDTH - 2 * PAD) as u32);
            let (tw, _) = text.measure(&label, &small);
            let y = px(top + ROW * rows as u32 / 2) - slh / 2;
            text.draw(pm, &label, &small, px(WIDTH / 2) - tw as i32 / 2, y, full);
        }
        let clip = Rect {
            x: 0,
            y: px(top) as u32,
            w: pm.width(),
            h: (s(ROW) * rows as f32) as u32,
        };
        let entries = self.vpn_entries();
        for (row, entry) in entries.iter().skip(self.vpn_top).take(rows).enumerate() {
            let y0 = top + row as u32 * ROW;
            match *entry {
                VpnEntry::Vpn(i) => {
                    let v = &self.state.vpns[i];
                    let on = v.link != VpnLink::Off;
                    let hovered = self.hovered.as_ref() == Some(&Spot::Vpn(v.path.clone()));
                    let open = self.vpn_open.as_deref() == Some(v.path.as_str());
                    if hovered || open || v.link == VpnLink::On {
                        let a = if v.link == VpnLink::On { 34 } else { 22 };
                        rounded(
                            pm,
                            s(PAD),
                            s(y0 + 2),
                            s(WIDTH - 2 * PAD),
                            s(ROW - 4),
                            s(6),
                            with_alpha(fg, a),
                        );
                    }
                    let icon = if v.link == VpnLink::On {
                        accent
                    } else {
                        with_alpha(fg, 170)
                    };
                    lock(pm, s(PAD + ICON_W / 2), s(y0 + ROW / 2) + s(1), scale * 1.2, icon);
                    // The switch.
                    let (x, y) = (s(WIDTH - PAD - 8 - SWITCH_W), s(y0 + (ROW - SWITCH_H) / 2));
                    let track = if on { accent } else { with_alpha(fg, 70) };
                    let track = if self.hovered == Some(Spot::VpnSwitch(v.path.clone())) {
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
                    let x = PAD + ICON_W + 4;
                    let max_w = s(WIDTH - PAD - 8 - SWITCH_W - 8 - x) as u32;
                    let name = text.ellipsize(&v.name, &st, max_w);
                    match self.vpn_status(v) {
                        Some((line, warn)) => {
                            let y = px(y0 + ROW / 2) - (lh + slh) / 2;
                            text.draw(pm, &name, &st, px(x), y, clip);
                            let line = text.ellipsize(line, &small, max_w);
                            let style = if warn {
                                Style {
                                    color: accent,
                                    ..small
                                }
                            } else {
                                small
                            };
                            text.draw(pm, &line, &style, px(x), y + lh, clip);
                        }
                        None => text.draw(pm, &name, &st, px(x), px(y0 + ROW / 2) - lh / 2, clip),
                    }
                }
                VpnEntry::Options(i) => {
                    let v = &self.state.vpns[i];
                    // "Connect automatically" with its box.
                    let x = PAD + ICON_W + 4;
                    let (bx, by) = (s(x), s(y0 + (ROW - CHECK) / 2));
                    let hovered = self.hovered == Some(Spot::VpnAuto(v.path.clone()));
                    if v.auto {
                        rounded(pm, bx, by, s(CHECK), s(CHECK), s(4), accent);
                        check(pm, bx, by, s(CHECK), scale, with_alpha(bg, 255));
                    } else {
                        let edge = with_alpha(fg, if hovered { 230 } else { 150 });
                        stroke_rounded(pm, bx, by, s(CHECK), s(CHECK), s(4), scale * 1.5, edge);
                    }
                    let lx = x + CHECK + 8;
                    let max_w = s(WIDTH - PAD - BTN_W - 8 - lx) as u32;
                    let label = text.ellipsize(tr(self.lang, Msg::VpnAuto), &small, max_w);
                    let style = Style {
                        color: with_alpha(fg, if hovered { 255 } else { 210 }),
                        ..small
                    };
                    text.draw(pm, &label, &style, px(lx), px(y0 + ROW / 2) - slh / 2, clip);
                    let b = self.hovered == Some(Spot::VpnRemove(v.path.clone()));
                    let (msg, fill) = if self.remove_sure {
                        (Msg::VpnRemoveSure, with_alpha(accent, if b { 255 } else { 220 }))
                    } else {
                        (Msg::VpnRemove, with_alpha(fg, if b { 60 } else { 32 }))
                    };
                    self.button(text, &small, pm, scale, y0, msg, fill);
                }
            }
        }
        if entries.len() > rows {
            let track_h = s(ROW) * rows as f32;
            let h = track_h * rows as f32 / entries.len() as f32;
            let y = s(top) + track_h * self.vpn_top as f32 / entries.len() as f32;
            rounded(pm, s(WIDTH) - s(5), y, s(3), h, s(1) * 1.5, with_alpha(fg, 70));
        }
    }

    /// A button at the right of row `y0`, filled with `fill`.
    #[allow(clippy::too_many_arguments)]
    fn button(
        &self,
        text: &mut Text,
        st: &Style,
        pm: &mut Pixmap,
        scale: f32,
        y0: u32,
        msg: Msg,
        fill: Color,
    ) {
        let s = |v: u32| v as f32 * scale;
        let (x, y) = (WIDTH - PAD - BTN_W, y0 + (ROW - BTN_H) / 2);
        rounded(pm, s(x), s(y), s(BTN_W), s(BTN_H), s(BTN_H) / 2.0, fill);
        let style = Style {
            color: Color { a: 255, ..st.color },
            ..*st
        };
        let label = text.ellipsize(tr(self.lang, msg), &style, s(BTN_W - 12) as u32);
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
}

/// The connection in use in words ("Wired: Office"; none without a name), and its state.
pub fn net_lines(lang: Lang, net: &NetState) -> (Option<String>, &'static str) {
    let kind = match net.kind {
        Kind::Wifi => Msg::NetWifi,
        Kind::Wired => Msg::NetWired,
        Kind::Vpn => Msg::NetVpn,
        Kind::Other => Msg::NetOther,
    };
    let name = (!net.name.is_empty()).then(|| {
        let mut line = format!("{}: {}", tr(lang, kind), net.name);
        if let Some(s) = net.strength {
            line.push_str(&format!(" ({s}%)"));
        }
        line
    });
    let link = match net.link {
        Link::Connected => Msg::NetConnected,
        Link::Limited => Msg::NetLimited,
        Link::Connecting => Msg::NetConnecting,
        _ => Msg::NetDisconnected,
    };
    (name, tr(lang, link))
}

pub(crate) fn with_alpha(c: Color, a: u8) -> Color {
    Color { a, ..c }
}

pub(crate) fn skia(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}

pub(crate) fn rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    if let Some(path) = crate::render::rounded_path(x, y, w, h, r) {
        pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, scale: f32, c: Color) {
    if let Some(path) = crate::render::rounded_path(x, y, w, h, r) {
        let stroke = Stroke {
            width: scale.max(1.0),
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
    }
}

pub(crate) fn circle(pm: &mut Pixmap, x: f32, y: f32, r: f32, c: Color) {
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
}

/// A check mark in the box at (`x`, `y`), `size` wide.
fn check(pm: &mut Pixmap, x: f32, y: f32, size: f32, scale: f32, c: Color) {
    let mut pb = PathBuilder::new();
    pb.move_to(x + size * 0.24, y + size * 0.52);
    pb.line_to(x + size * 0.43, y + size * 0.70);
    pb.line_to(x + size * 0.76, y + size * 0.32);
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width: 1.8 * scale,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
    }
}

/// A small padlock centred at (`cx`, `cy`).
fn lock(pm: &mut Pixmap, cx: f32, cy: f32, scale: f32, c: Color) {
    let u = scale;
    rounded(pm, cx - 5.0 * u, cy - 1.0 * u, 10.0 * u, 7.5 * u, 1.5 * u, c);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 3.2 * u, cy - 1.0 * u);
    pb.line_to(cx - 3.2 * u, cy - 3.5 * u);
    pb.cubic_to(
        cx - 3.2 * u,
        cy - 8.0 * u,
        cx + 3.2 * u,
        cy - 8.0 * u,
        cx + 3.2 * u,
        cy - 3.5 * u,
    );
    pb.line_to(cx + 3.2 * u, cy - 1.0 * u);
    if let Some(path) = pb.finish() {
        let stroke = Stroke {
            width: 1.6 * u,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(ssid: &str, security: Security, saved: bool, active: bool) -> Network {
        Network {
            ssid: ssid.into(),
            strength: 60,
            security,
            saved,
            active,
        }
    }

    fn popup() -> WifiPopup {
        let mut p = WifiPopup::new(Lang::En, None, true, true, NetState::default(), 1000);
        p.set_state(WifiState {
            read: true,
            nm: true,
            device: true,
            enabled: true,
            networks: vec![
                net("Home", Security::Psk, true, true),
                net("Cafe", Security::Open, false, false),
                net("Neighbour", Security::Psk, false, false),
                net("Office", Security::Other, false, false),
            ],
            phase: Phase::Idle,
            vpns: vec![
                vpn("/s/1", "Office VPN", false, VpnLink::On),
                vpn("/s/2", "Home", true, VpnLink::Off),
            ],
            vpn_failed: None,
        });
        p
    }

    fn vpn(path: &str, name: &str, auto: bool, link: VpnLink) -> Vpn {
        Vpn {
            path: path.into(),
            name: name.into(),
            wireguard: true,
            auto,
            link,
        }
    }

    fn vpn_y(p: &WifiPopup, row: u32) -> f64 {
        f64::from(p.vpn_list_top() + row * ROW + ROW / 2)
    }

    fn row_y(row: u32) -> f64 {
        f64::from(WifiPopup::list_top() + row * ROW + ROW / 2)
    }

    fn key(sym: Keysym, utf8: Option<&str>) -> KeyEvent {
        KeyEvent {
            time: 0,
            raw_code: 0,
            keysym: sym,
            utf8: utf8.map(String::from),
        }
    }

    #[test]
    fn spots() {
        let p = popup();
        let x = f64::from(WIDTH / 2);
        assert_eq!(p.spot_at(x, row_y(0)), Some(Spot::Network("Home".into())));
        assert_eq!(
            p.spot_at(f64::from(WIDTH - PAD - 10), row_y(0)),
            Some(Spot::Disconnect)
        );
        assert_eq!(p.spot_at(x, row_y(2)), Some(Spot::Network("Neighbour".into())));
        assert_eq!(p.spot_at(x, row_y(5)), None);
        assert_eq!(
            p.spot_at(f64::from(WIDTH - PAD - 10), f64::from(PAD + HEAD / 2)),
            Some(Spot::Switch)
        );
        let foot = p.vpn_list_top() + VPN_ROWS as u32 * ROW + GAP + FOOT / 2;
        assert_eq!(p.spot_at(x, f64::from(foot)), Some(Spot::Editor));
        assert_eq!(p.size().1, foot + FOOT / 2 + PAD);
    }

    #[test]
    fn password_field() {
        let mut p = popup();
        let x = f64::from(WIDTH / 2);
        // A secured network not saved yet opens the field under it.
        assert_eq!(p.press(x, row_y(2)), Some(Press::Redraw));
        assert!(p.asking());
        assert_eq!(p.spot_at(x - 60.0, row_y(3)), Some(Spot::Field));
        assert_eq!(
            p.spot_at(f64::from(WIDTH - PAD - 10), row_y(3)),
            Some(Spot::Connect)
        );
        // Too short to be a WPA password: Enter does nothing.
        assert_eq!(p.key(&key(Keysym::a, Some("a"))), Some(Press::Redraw));
        assert_eq!(p.key(&key(Keysym::Return, None)), None);
        for _ in 0..7 {
            p.key(&key(Keysym::b, Some("b")));
        }
        assert_eq!(p.key(&key(Keysym::BackSpace, None)), Some(Press::Redraw));
        assert_eq!(p.password, "abbbbbb");
        p.key(&key(Keysym::c, Some("c")));
        assert_eq!(p.key(&key(Keysym::Return, None)), Some(Press::Redraw));
        assert!(!p.asking());
        assert!(p.password.is_empty());
        // Escape closes the field, then the popup.
        p.press(x, row_y(2));
        assert_eq!(p.key(&key(Keysym::Escape, None)), Some(Press::Redraw));
        assert_eq!(p.key(&key(Keysym::Escape, None)), Some(Press::Close));
    }

    #[test]
    fn wrong_password_asks_again() {
        let mut p = popup();
        let mut st = p.state.clone();
        st.phase = Phase::Failed {
            ssid: "Neighbour".into(),
            password: true,
        };
        assert!(p.set_state(st));
        assert!(p.asking());
        let n = p.state.networks[2].clone();
        assert_eq!(p.status(&n), Some(("Wrong password, try again", true)));
    }

    #[test]
    fn enterprise_and_open() {
        let mut p = popup();
        let x = f64::from(WIDTH / 2);
        p.press(x, row_y(3));
        assert!(!p.asking());
        let n = p.state.networks[3].clone();
        assert!(p.status(&n).is_some_and(|(_, warn)| warn));
        // An open network connects at once (no field).
        p.press(x, row_y(1));
        assert!(!p.asking());
    }

    #[test]
    fn scrolling() {
        let mut p = popup();
        assert!(!p.scroll(row_y(0), 1));
        let mut st = p.state.clone();
        st.networks = (0..12)
            .map(|i| net(&format!("N{i}"), Security::Open, false, false))
            .collect();
        p.set_state(st);
        assert!(p.scroll(row_y(0), 3));
        assert!(p.scroll(row_y(0), 10));
        assert_eq!(p.top, 12 - ROWS);
        // The VPN list scrolls on its own.
        assert!(!p.scroll(vpn_y(&p, 0), 1));
        assert_eq!(p.top, 12 - ROWS);
        assert!(p.scroll(row_y(0), -20));
        assert_eq!(p.top, 0);
    }

    #[test]
    fn vpn_rows() {
        let mut p = popup();
        let x = f64::from(WIDTH / 2);
        let switch = f64::from(WIDTH - PAD - 8 - SWITCH_W / 2);
        let head = f64::from(p.vpn_head() + HEAD / 2);
        assert_eq!(p.spot_at(f64::from(WIDTH - PAD - 20), head), Some(Spot::AddVpn));
        assert_eq!(p.press(f64::from(WIDTH - PAD - 20), head), Some(Press::ImportVpn));
        assert_eq!(p.spot_at(x, vpn_y(&p, 0)), Some(Spot::Vpn("/s/1".into())));
        assert_eq!(
            p.spot_at(switch, vpn_y(&p, 1)),
            Some(Spot::VpnSwitch("/s/2".into()))
        );
        assert_eq!(p.spot_at(x, vpn_y(&p, 2)), None);
        // Status lines: connected, connects by itself, failed.
        assert_eq!(p.vpn_status(&p.state.vpns[0].clone()), Some(("Connected", false)));
        assert_eq!(
            p.vpn_status(&p.state.vpns[1].clone()),
            Some(("Connect automatically", false))
        );
        let mut st = p.state.clone();
        st.vpn_failed = Some("/s/2".into());
        p.set_state(st);
        assert_eq!(
            p.vpn_status(&p.state.vpns[1].clone()),
            Some(("Could not connect", true))
        );
        // A click opens the options under the row; Remove asks once more.
        assert_eq!(p.press(x, vpn_y(&p, 0)), Some(Press::Redraw));
        assert_eq!(
            p.spot_at(f64::from(PAD + ICON_W + 10), vpn_y(&p, 1)),
            Some(Spot::VpnAuto("/s/1".into()))
        );
        let remove = f64::from(WIDTH - PAD - 10);
        assert_eq!(
            p.spot_at(remove, vpn_y(&p, 1)),
            Some(Spot::VpnRemove("/s/1".into()))
        );
        assert_eq!(p.spot_at(x, vpn_y(&p, 2)), Some(Spot::Vpn("/s/2".into())));
        p.press(remove, vpn_y(&p, 1));
        assert!(p.remove_sure);
        p.press(remove, vpn_y(&p, 1));
        assert!(!p.remove_sure);
        assert_eq!(p.vpn_open, None);
        // The connection gone: its options close.
        p.press(x, vpn_y(&p, 1));
        assert_eq!(p.vpn_open.as_deref(), Some("/s/2"));
        let mut st = p.state.clone();
        st.vpns.pop();
        p.set_state(st);
        assert_eq!(p.vpn_open, None);
    }

    #[test]
    fn fits_a_low_screen() {
        let size = |wifi, room| {
            let p = WifiPopup::new(Lang::En, None, true, wifi, NetState::default(), room);
            (p.size().1, p.rows, p.vpn_rows)
        };
        assert_eq!(size(true, 1000), (598, ROWS, VPN_ROWS));
        assert_eq!(size(true, 598), (598, ROWS, VPN_ROWS));
        // 1024x600 with a panel.
        let (h, rows, vpn) = size(true, 540);
        assert!(h <= 540 && rows == 6 && vpn == 2, "{h} {rows} {vpn}");
        for room in 250..700 {
            assert!(
                size(true, room).0 <= room && size(false, room).0 <= room,
                "{room}"
            );
        }
    }

    #[test]
    fn the_connection_in_words() {
        let mut net = NetState {
            link: Link::Limited,
            kind: Kind::Wired,
            name: "Office".into(),
            strength: None,
        };
        assert_eq!(
            net_lines(Lang::En, &net),
            (Some("Wired: Office".into()), tr(Lang::En, Msg::NetLimited))
        );
        let mut p = WifiPopup::new(Lang::En, None, false, false, net.clone(), 1000);
        assert!(!p.set_net(&net));
        net.link = Link::Connected;
        assert!(p.set_net(&net));
        net.name.clear();
        assert_eq!(net_lines(Lang::En, &net).0, None);
    }

    #[test]
    fn vpn_without_wifi() {
        let mut p = WifiPopup::new(Lang::En, None, false, false, NetState::default(), 1000);
        p.set_state(WifiState {
            read: true,
            nm: true,
            vpns: (0..8)
                .map(|i| vpn(&format!("/s/{i}"), &format!("V{i}"), false, VpnLink::Off))
                .collect(),
            ..WifiState::default()
        });
        let x = f64::from(WIDTH / 2);
        // The VPN part comes under the connection in use.
        assert_eq!(p.vpn_head(), PAD + ROW + GAP);
        assert_eq!(p.spot_at(x, f64::from(PAD + ROW / 2)), None);
        assert_eq!(
            p.spot_at(f64::from(WIDTH - PAD - 20), f64::from(p.vpn_head() + HEAD / 2)),
            Some(Spot::AddVpn)
        );
        assert_eq!(p.spot_at(x, vpn_y(&p, 0)), Some(Spot::Vpn("/s/0".into())));
        assert_eq!(p.size().1, p.vpn_list_top() + VPN_ROWS_ALONE as u32 * ROW + PAD);
        assert!(p.scroll(0.0, 5));
        assert_eq!(p.vpn_top, 8 - VPN_ROWS_ALONE);
        // Options of the last row are scrolled into sight.
        p.press(x, vpn_y(&p, VPN_ROWS_ALONE as u32 - 1));
        assert_eq!(p.vpn_open.as_deref(), Some("/s/7"));
        assert_eq!(p.vpn_top, 9 - VPN_ROWS_ALONE);
    }
}
