//! The "Night light" page: warmer colours in the evening, when (sunset to sunrise, between
//! two times, always), how warm and how slowly it fades. The shell applies every change
//! at once.

use iced::widget::{checkbox, column, pick_list, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, DayTime, Lang, NightSchedule};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Temperature,
    Fade,
}

#[derive(Debug, Clone)]
pub enum Message {
    Enabled(bool),
    Schedule(Choice),
    From(String),
    To(String),
    Drag(Slider, f32),
    Release,
}

/// A schedule with its name, for the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    schedule: NightSchedule,
    name: &'static str,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

#[derive(Default)]
pub struct NightPage {
    dragged: Option<(Slider, f32)>,
}

/// The times offered: every half hour.
fn times() -> Vec<String> {
    (0..48)
        .map(|i| format!("{:02}:{:02}", i / 2, i % 2 * 30))
        .collect()
}

impl NightPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            Message::Enabled(on) => Some(Write::Bool(&["night_light", "enabled"], on)),
            Message::Schedule(c) => Some(Write::Str(
                &["night_light", "schedule"],
                match c.schedule {
                    NightSchedule::Sunset => "sunset",
                    NightSchedule::Times => "times",
                    NightSchedule::Always => "always",
                }
                .into(),
            )),
            Message::From(t) => Some(Write::Str(&["night_light", "from"], t)),
            Message::To(t) => Some(Write::Str(&["night_light", "to"], t)),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                let int = v.round() as i64;
                Some(match s {
                    Slider::Temperature => Write::Int(&["night_light", "temperature"], int),
                    Slider::Fade => Write::Int(&["night_light", "fade"], int),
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
        let night = &config.night_light;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let with_value = |s: Slider, range: std::ops::RangeInclusive<f32>, step: f32, saved: f32| {
            let v = self.value(s, saved);
            let shown = match s {
                Slider::Temperature => format!("{v:.0} K"),
                Slider::Fade => format!("{v:.0} min"),
            };
            let el: Element<'a, Message> = row![
                slider(range, v, move |v| Message::Drag(s, v))
                    .step(step)
                    .on_release(Message::Release)
                    .width(ILength::Fill),
                text(shown).width(64),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into();
            el
        };
        let choices = [
            (NightSchedule::Sunset, Msg::NightSunset),
            (NightSchedule::Times, Msg::NightTimes),
            (NightSchedule::Always, Msg::NightAlways),
        ]
        .map(|(schedule, m)| Choice { schedule, name: t(m) });
        let chosen = choices.iter().copied().find(|c| c.schedule == night.schedule);
        let time = |label: Msg, value: DayTime, msg: fn(String) -> Message| {
            labeled(
                t(label),
                pick_list(times(), Some(value.to_string()), msg).width(120).into(),
            )
        };
        let mut page = column![
            text(t(Msg::NightLight)).size(22),
            rule::horizontal(1),
            checkbox(night.enabled)
                .label(t(Msg::NightEnabled))
                .on_toggle(Message::Enabled),
            labeled(
                t(Msg::NightTemperature),
                with_value(
                    Slider::Temperature,
                    2000.0..=6000.0,
                    100.0,
                    night.temperature.get() as f32
                ),
            ),
            labeled(
                t(Msg::NightSchedule),
                pick_list(choices.to_vec(), chosen, Message::Schedule).into(),
            ),
        ]
        .spacing(16);
        if night.schedule == NightSchedule::Times {
            page = page
                .push(time(Msg::NightFrom, night.from, Message::From))
                .push(time(Msg::NightTo, night.to, Message::To));
        }
        if night.schedule != NightSchedule::Always {
            page = page.push(labeled(
                t(Msg::NightFade),
                with_value(Slider::Fade, 0.0..=120.0, 5.0, night.fade.get() as f32),
            ));
        }
        if night.schedule == NightSchedule::Sunset {
            page = page.push(text(t(Msg::NightPlaceHelp)).size(12).style(text::secondary));
        }
        page.push(text(t(Msg::NightHelp)).size(12).style(text::secondary))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_become_writes() {
        let mut page = NightPage::default();
        assert_eq!(
            page.update(Message::Enabled(true)),
            Some(Write::Bool(&["night_light", "enabled"], true))
        );
        let times = Choice {
            schedule: NightSchedule::Times,
            name: "",
        };
        assert_eq!(
            page.update(Message::Schedule(times)),
            Some(Write::Str(&["night_light", "schedule"], "times".into()))
        );
        assert_eq!(page.update(Message::Drag(Slider::Temperature, 3449.0)), None);
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Int(&["night_light", "temperature"], 3449))
        );
    }

    #[test]
    fn written_values_load_back() {
        let list = times();
        assert_eq!(
            (list.len(), list[0].as_str(), list[47].as_str()),
            (48, "00:00", "23:30")
        );
        let text = format!(
            "[night_light]\nenabled = true\ntemperature = 2000\nschedule = \"times\"\nfrom = \"{}\"\nto = \"{}\"\nfade = 120\n",
            list[47], list[13]
        );
        let loaded = jantar_config::parse(&text).map(|l| l.config.night_light.to.to_string());
        assert_eq!(loaded.ok().as_deref(), Some("06:30"));
    }
}
