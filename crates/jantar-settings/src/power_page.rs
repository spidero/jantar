//! The "Power" page: the screensaver (when, how dim, the clock, the animation, a preview),
//! when the screens go off and the screen locks after no use, locking before sleep, and
//! the battery (the percentage on the panel, the warning levels).
//!
//! Like the terminal page it keeps only slider positions while they are dragged, and
//! every change becomes one `Write`; the shell applies it at once.

use iced::widget::{button, checkbox, column, radio, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Lang, ScreensaverAnimation};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Saver,
    Dim,
    ScreenOff,
    Lock,
    Low,
    Critical,
}

#[derive(Debug, Clone)]
pub enum Message {
    Clock(bool),
    Animation(ScreensaverAnimation),
    /// Show the screensaver now, full screen.
    Preview,
    LockBeforeSleep(bool),
    Percent(bool),
    Drag(Slider, f32),
    Release,
}

#[derive(Default)]
pub struct PowerPage {
    dragged: Option<(Slider, f32)>,
}

impl PowerPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            Message::Clock(on) => Some(Write::Bool(&["screensaver", "clock"], on)),
            Message::Animation(a) => Some(Write::Str(
                &["screensaver", "animation"],
                match a {
                    ScreensaverAnimation::None => "none",
                    ScreensaverAnimation::Drift => "drift",
                }
                .into(),
            )),
            Message::Preview => {
                tell_shell();
                None
            }
            Message::LockBeforeSleep(on) => Some(Write::Bool(&["power", "lock_before_sleep"], on)),
            Message::Percent(on) => Some(Write::Bool(&["panel", "widget", "battery", "percent"], on)),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                let int = v.round() as i64;
                Some(match s {
                    Slider::Saver => Write::Int(&["screensaver", "after"], int),
                    Slider::Dim => {
                        Write::Float(&["screensaver", "dim"], (f64::from(v) * 100.0).round() / 100.0)
                    }
                    Slider::ScreenOff => Write::Int(&["power", "screen_off_after"], int),
                    Slider::Lock => Write::Int(&["power", "lock_after"], int),
                    Slider::Low => Write::Int(&["panel", "widget", "battery", "low"], int),
                    Slider::Critical => Write::Int(&["panel", "widget", "battery", "critical"], int),
                })
            }
        }
    }

    fn value(&self, s: Slider, saved: f32) -> f32 {
        match self.dragged {
            Some((d, v)) if d == s => v,
            _ => saved,
        }
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let power = &config.power;
        let battery = &config.panel.widget.battery;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let with_value = |s: Slider, range: std::ops::RangeInclusive<f32>, saved: f32| {
            let v = self.value(s, saved);
            let shown = match s {
                Slider::Saver | Slider::ScreenOff | Slider::Lock if v.round() == 0.0 => {
                    t(Msg::Never).to_string()
                }
                Slider::Saver | Slider::ScreenOff | Slider::Lock => format!("{v:.0} min"),
                Slider::Dim => format!("{:.0}%", v * 100.0),
                Slider::Low | Slider::Critical => format!("{v:.0}%"),
            };
            let el: Element<'a, Message> = row![
                slider(range, v, move |v| Message::Drag(s, v))
                    .step(if s == Slider::Dim { 0.05_f32 } else { 1.0 })
                    .on_release(Message::Release)
                    .width(ILength::Fill),
                text(shown).width(64),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into();
            el
        };
        let saver = &config.screensaver;
        let anim =
            |a: ScreensaverAnimation, m: Msg| radio(t(m), a, Some(saver.animation), Message::Animation);
        column![
            text(t(Msg::Power)).size(22),
            rule::horizontal(1),
            text(t(Msg::Screensaver)).size(18),
            labeled(
                t(Msg::ScreensaverAfter),
                with_value(Slider::Saver, 0.0..=60.0, saver.after.get() as f32),
            ),
            labeled(
                t(Msg::ScreensaverDim),
                with_value(Slider::Dim, 0.0..=0.9, saver.dim.get()),
            ),
            checkbox(saver.clock)
                .label(t(Msg::ScreensaverClock))
                .on_toggle(Message::Clock),
            labeled(
                t(Msg::ScreensaverAnimation),
                row![
                    anim(ScreensaverAnimation::None, Msg::AnimationNone),
                    anim(ScreensaverAnimation::Drift, Msg::AnimationDrift),
                ]
                .spacing(20)
                .into(),
            ),
            row![
                button(text(t(Msg::Preview))).on_press(Message::Preview),
                text(t(Msg::ScreensaverHelp))
                    .size(12)
                    .style(text::secondary)
                    .width(ILength::Fill),
            ]
            .spacing(16)
            .align_y(iced::Center),
            text(t(Msg::ScreenAndLock)).size(18),
            labeled(
                t(Msg::ScreenOffAfter),
                with_value(Slider::ScreenOff, 0.0..=60.0, power.screen_off_after.get() as f32),
            ),
            labeled(
                t(Msg::LockAfter),
                with_value(Slider::Lock, 0.0..=60.0, power.lock_after.get() as f32),
            ),
            checkbox(power.lock_before_sleep)
                .label(t(Msg::LockBeforeSleep))
                .on_toggle(Message::LockBeforeSleep),
            text(t(Msg::Battery)).size(18),
            checkbox(battery.percent)
                .label(t(Msg::BatteryPercent))
                .on_toggle(Message::Percent),
            labeled(
                t(Msg::BatteryLow),
                with_value(Slider::Low, 5.0..=50.0, battery.low.get() as f32),
            ),
            labeled(
                t(Msg::BatteryCritical),
                with_value(Slider::Critical, 1.0..=25.0, battery.critical.get() as f32),
            ),
            text(t(Msg::PowerHelp)).size(12).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }
}

/// Ask the running shell to show the screensaver (the preview).
fn tell_shell() {
    use std::io::Write as _;
    let Some(path) = jantar_config::runtime_file("jantar", "sock") else {
        return;
    };
    if let Ok(mut s) = std::os::unix::net::UnixStream::connect(path) {
        let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let _ = s.write_all(b"screensaver\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_become_writes() {
        let mut page = PowerPage::default();
        assert_eq!(
            page.update(Message::LockBeforeSleep(false)),
            Some(Write::Bool(&["power", "lock_before_sleep"], false))
        );
        assert_eq!(page.update(Message::Drag(Slider::Lock, 0.3)), None);
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["power", "lock_after"], 0))
        );
        page.update(Message::Drag(Slider::Dim, 0.6000001));
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Float(&["screensaver", "dim"], 0.6))
        );
        assert_eq!(
            page.update(Message::Animation(ScreensaverAnimation::Drift)),
            Some(Write::Str(&["screensaver", "animation"], "drift".into()))
        );
        page.update(Message::Drag(Slider::Critical, 7.0));
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["panel", "widget", "battery", "critical"], 7))
        );
    }

    #[test]
    fn written_values_load_back() {
        // The slider ends are valid in jantar.toml.
        let text = "[screensaver]\nafter = 60\ndim = 0.9\nanimation = \"drift\"\n\
                    [power]\nscreen_off_after = 60\nlock_after = 0\nlock_before_sleep = false\n\
                    [panel.widget.battery]\nlow = 50\ncritical = 1\npercent = false\n";
        let loaded = jantar_config::parse(text).map(|l| l.config.power.lock_after.get());
        assert_eq!(loaded.ok(), Some(0));
    }
}
