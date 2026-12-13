//! The "Mouse and touchpad" page: pointer speed and acceleration, scrolling, the left-handed
//! buttons, and for a touchpad tap to click and ignoring it while typing. labwc applies them
//! (libinput): the shell writes its configuration and asks it to read it again.

use iced::widget::{checkbox, column, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    MouseSpeed,
    MouseScroll,
    PadSpeed,
    PadScroll,
}

impl Slider {
    fn key(self) -> &'static [&'static str] {
        match self {
            Self::MouseSpeed => &["input", "mouse", "speed"],
            Self::MouseScroll => &["input", "mouse", "scroll_speed"],
            Self::PadSpeed => &["input", "touchpad", "speed"],
            Self::PadScroll => &["input", "touchpad", "scroll_speed"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    LeftHanded,
    MouseAccel,
    MouseNatural,
    PadAccel,
    PadTap,
    PadNatural,
    PadTyping,
}

impl Switch {
    fn key(self) -> &'static [&'static str] {
        match self {
            Self::LeftHanded => &["input", "left_handed"],
            Self::MouseAccel => &["input", "mouse", "acceleration"],
            Self::MouseNatural => &["input", "mouse", "natural_scroll"],
            Self::PadAccel => &["input", "touchpad", "acceleration"],
            Self::PadTap => &["input", "touchpad", "tap"],
            Self::PadNatural => &["input", "touchpad", "natural_scroll"],
            Self::PadTyping => &["input", "touchpad", "disable_while_typing"],
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Toggle(Switch, bool),
    Drag(Slider, f32),
    Release,
}

#[derive(Default)]
pub struct MousePage {
    dragged: Option<(Slider, f32)>,
}

/// Rounds a slider's value to the step written into the file (two decimals).
fn round(v: f32) -> f64 {
    (f64::from(v) * 20.0).round() / 20.0
}

impl MousePage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message) -> Option<Write> {
        match message {
            Message::Toggle(s, on) => Some(Write::Bool(s.key(), on)),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                Some(Write::Float(s.key(), round(v)))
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
        let input = &config.input;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        // Speed: -1..1 shown as -100..100 %, 0 the device's default.
        let speed = |s: Slider, saved: f32| -> Element<'a, Message> {
            let v = self.value(s, saved);
            row![
                slider(-1.0f32..=1.0, v, move |v| Message::Drag(s, v))
                    .step(0.05f32)
                    .on_release(Message::Release)
                    .width(ILength::Fill),
                text(format!("{:+.0} %", v * 100.0)).width(64),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into()
        };
        let scroll = |s: Slider, saved: f32| -> Element<'a, Message> {
            let v = self.value(s, saved);
            row![
                slider(0.2f32..=5.0, v, move |v| Message::Drag(s, v))
                    .step(0.05f32)
                    .on_release(Message::Release)
                    .width(ILength::Fill),
                text(format!("× {v:.2}")).width(64),
            ]
            .spacing(12)
            .align_y(iced::Center)
            .into()
        };
        let switch = |s: Switch, on: bool, m: Msg| -> Element<'a, Message> {
            checkbox(on)
                .label(t(m))
                .on_toggle(move |on| Message::Toggle(s, on))
                .into()
        };
        let m = &input.mouse;
        let p = &input.touchpad;
        column![
            text(t(Msg::MouseTouchpad)).size(22),
            rule::horizontal(1),
            text(t(Msg::Mouse)).size(18),
            labeled(t(Msg::PointerSpeed), speed(Slider::MouseSpeed, m.speed.get())),
            labeled(
                t(Msg::ScrollSpeed),
                scroll(Slider::MouseScroll, m.scroll_speed.get())
            ),
            switch(Switch::MouseAccel, m.acceleration, Msg::Acceleration),
            switch(Switch::MouseNatural, m.natural_scroll, Msg::NaturalScroll),
            switch(Switch::LeftHanded, input.left_handed, Msg::LeftHanded),
            text(t(Msg::Touchpad)).size(18),
            labeled(t(Msg::PointerSpeed), speed(Slider::PadSpeed, p.speed.get())),
            labeled(
                t(Msg::ScrollSpeed),
                scroll(Slider::PadScroll, p.scroll_speed.get())
            ),
            switch(Switch::PadTap, p.tap, Msg::TapToClick),
            switch(Switch::PadTyping, p.disable_while_typing, Msg::DisableWhileTyping),
            switch(Switch::PadAccel, p.acceleration, Msg::Acceleration),
            switch(Switch::PadNatural, p.natural_scroll, Msg::NaturalScroll),
            text(t(Msg::MouseHelp)).size(12).style(text::secondary),
        ]
        .spacing(16)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes() {
        let mut page = MousePage::default();
        assert_eq!(
            page.update(Message::Toggle(Switch::PadTap, false)),
            Some(Write::Bool(&["input", "touchpad", "tap"], false))
        );
        assert_eq!(page.update(Message::Drag(Slider::MouseSpeed, -0.312)), None);
        assert_eq!(
            page.update(Message::Release),
            Some(Write::Float(&["input", "mouse", "speed"], -0.3))
        );
        assert_eq!(page.update(Message::Release), None);
    }

    #[test]
    fn written_values_load_back() {
        let text = "[input]\nleft_handed = true\n[input.mouse]\nspeed = -0.3\nscroll_speed = 2.5\n\
                    [input.touchpad]\ntap = false\nspeed = 1.0\n";
        let config = jantar_config::parse(text).expect("valid");
        assert!(!config.config.input.touchpad.tap);
        assert!((config.config.input.mouse.speed.get() + 0.3).abs() < 1e-6);
    }
}
