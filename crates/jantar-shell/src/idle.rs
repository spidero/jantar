//! Idle time: the screensaver shows after `[screensaver] after` minutes without use, the
//! screens go off after `[power] screen_off_after`, the screen locks after `lock_after` (ext-idle-notify-v1; the compositor counts the time,
//! so the shell sleeps meanwhile). The screens come back on with the first use.
//!
//! The notifications respect idle inhibitors: a video player that asks to keep the
//! screen on holds both back. So does a program that asks logind (see `inhibit`): the
//! notifications still come then, and are acted on at its end at the latest.

use jantar_config::Power;
use smithay_client_toolkit::reexports::{
    client::{
        Connection, QueueHandle,
        globals::GlobalList,
        protocol::{wl_output::WlOutput, wl_seat::WlSeat},
    },
    protocols::ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    },
    protocols_wlr::output_power_management::v1::client::{
        zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
    },
};

use crate::shell::{Ignore, Shell};

/// What an idle notification is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Screensaver,
    ScreenOff,
    Lock,
}

/// User data of an idle notification.
pub struct Notification(Kind);

impl smithay_client_toolkit::dispatch2::Dispatch2<ExtIdleNotificationV1, Shell> for Notification {
    fn event(
        &self,
        shell: &mut Shell,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => shell.idled(self.0),
            ext_idle_notification_v1::Event::Resumed => shell.resumed(self.0),
            _ => {}
        }
    }
}

/// A minute of the settings in milliseconds. Tests shorten it (JANTAR_IDLE_UNIT_MS=1000:
/// the settings count in seconds).
pub fn minute_ms() -> u32 {
    std::env::var("JANTAR_IDLE_UNIT_MS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&ms| ms > 0)
        .unwrap_or(60_000)
}

pub struct Idle {
    notifier: Option<ExtIdleNotifierV1>,
    power: Option<ZwlrOutputPowerManagerV1>,
    notifications: Vec<ExtIdleNotificationV1>,
    /// The settings the notifications were made for: screensaver, screens off, lock.
    armed: Option<(u32, u32, u32)>,
    /// The screens were turned off here and not yet back on.
    off: bool,
    /// A program asked logind to keep the computer from going idle.
    pub inhibited: bool,
    /// What came while `inhibited` and was not acted on; the first use takes it away.
    held: Vec<Kind>,
}

impl Idle {
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Self {
        let notifier = globals.bind(qh, 1..=1, Ignore).ok();
        if notifier.is_none() {
            log::info!("idle: the compositor has no ext_idle_notifier_v1; no screen off or lock when idle");
        }
        Self {
            notifier,
            power: globals.bind(qh, 1..=1, Ignore).ok(),
            notifications: Vec::new(),
            armed: None,
            off: false,
            inhibited: false,
            held: Vec::new(),
        }
    }

    /// `kind` came while a program holds idling back.
    pub fn hold(&mut self, kind: Kind) {
        if !self.held.contains(&kind) {
            self.held.push(kind);
        }
    }

    /// In use again: `kind` will come anew.
    pub fn forget(&mut self, kind: Kind) {
        self.held.retain(|k| *k != kind);
    }

    /// What was held back and is still due.
    pub fn take_held(&mut self) -> Vec<Kind> {
        std::mem::take(&mut self.held)
    }

    /// (Re)make the notifications for `power` and the screensaver shown after `saver`
    /// minutes (nothing when they are already right). The screensaver is left out when
    /// the screens would go off first.
    pub fn arm(&mut self, power: &Power, saver: u32, seat: Option<&WlSeat>, qh: &QueueHandle<Shell>) {
        let off = power.screen_off_after.get();
        let saver = if off > 0 && saver >= off { 0 } else { saver };
        let want = (saver, off, power.lock_after.get());
        let (Some(notifier), Some(seat)) = (&self.notifier, seat) else {
            return;
        };
        if self.armed == Some(want) {
            return;
        }
        for n in self.notifications.drain(..) {
            n.destroy();
        }
        self.held.clear();
        let unit = minute_ms();
        let minutes = |m: u32| m.saturating_mul(unit);
        if want.0 > 0 {
            let n =
                notifier.get_idle_notification(minutes(want.0), seat, qh, Notification(Kind::Screensaver));
            self.notifications.push(n);
        }
        if want.1 > 0 && self.power.is_some() {
            let n = notifier.get_idle_notification(minutes(want.1), seat, qh, Notification(Kind::ScreenOff));
            self.notifications.push(n);
        }
        if want.2 > 0 {
            let n = notifier.get_idle_notification(minutes(want.2), seat, qh, Notification(Kind::Lock));
            self.notifications.push(n);
        }
        log::info!(
            "idle: screensaver after {} min, screens off after {} min, lock after {} min (0 = never)",
            want.0,
            want.1,
            want.2
        );
        self.armed = Some(want);
    }

    /// The seat went away: its notifications are gone too.
    pub fn disarm(&mut self) {
        for n in self.notifications.drain(..) {
            n.destroy();
        }
        self.held.clear();
        self.armed = None;
    }

    /// Whether the screens were turned off here.
    pub fn is_off(&self) -> bool {
        self.off
    }

    /// Turn every screen off.
    pub fn screens_off(&mut self, outputs: impl Iterator<Item = WlOutput>, qh: &QueueHandle<Shell>) {
        if self.power.is_none() || self.off {
            return;
        }
        self.set_power(outputs, Mode::Off, qh);
        self.off = true;
        log::info!("idle: screens off");
    }

    /// Turn the screens back on (after use, or when told to lock while they are off).
    pub fn screens_on(&mut self, outputs: impl Iterator<Item = WlOutput>, qh: &QueueHandle<Shell>) {
        if !self.off {
            return;
        }
        self.set_power(outputs, Mode::On, qh);
        self.off = false;
        log::info!("idle: screens on");
    }

    /// Only one client at a time may control an output's power: the control is let go at
    /// once (the mode stays), or wayvnc could not turn on a screen somebody connects to
    /// and would show it grey for good.
    fn set_power(&self, outputs: impl Iterator<Item = WlOutput>, mode: Mode, qh: &QueueHandle<Shell>) {
        let Some(power) = &self.power else { return };
        for output in outputs {
            let control = power.get_output_power(&output, qh, Ignore);
            control.set_mode(mode);
            control.destroy();
        }
    }
}
