//! The "Power" page: the screensaver (when, how dim, the animation, its panels, a preview),
//! when the screens go off and the screen locks after no use, locking before sleep, and
//! the battery (the percentage on the panel, the warning levels).
//!
//! Like the terminal page it keeps only slider positions while they are dragged, and
//! every change becomes one `Write`; the shell applies it at once.

use iced::widget::{button, checkbox, column, pick_list, row, rule, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Config, Fraction, Lang, SaverPanel, ScreensaverAnimation, TileSize};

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

/// A choice of a pick list: a value and what the user reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice<T> {
    pub value: T,
    pub label: String,
}

impl<T> std::fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Animation(ScreensaverAnimation),
    /// Show the screensaver now, full screen.
    Preview,
    /// Show it to place the panels with the mouse.
    Arrange,
    PanelSize(usize, TileSize),
    PanelRemove(usize),
    PanelAdd(String),
    LockBeforeSleep(bool),
    Percent(bool),
    Drag(Slider, f32),
    Release,
}

#[derive(Default)]
pub struct PowerPage {
    dragged: Option<(Slider, f32)>,
    /// Installed plugins with a desktop view (they can stand on the screensaver): name and
    /// title, read when the page opens.
    plugins: Vec<(String, String)>,
    /// Those with an animation for it, likewise.
    animations: Vec<(String, String)>,
}

/// Where a new panel goes: the free corner farthest from the others.
const SPOTS: [(f32, f32); 6] = [
    (0.85, 0.2),
    (0.15, 0.2),
    (0.85, 0.8),
    (0.15, 0.8),
    (0.5, 0.85),
    (0.5, 0.15),
];

/// One change to `[[screensaver.panels]]`, applied to the file as it is when written:
/// the shell writes the places of dragged panels to the same list.
#[derive(Debug, Clone, PartialEq)]
pub enum PanelEdit {
    Size {
        index: usize,
        name: String,
        size: TileSize,
    },
    Remove {
        index: usize,
        name: String,
    },
    Add(String),
}

impl PanelEdit {
    /// The panels after the edit, from those `config` shows (a clock hidden by
    /// `clock = false` of version 0.9 goes); None when the edit no longer fits them.
    pub fn apply(&self, config: &Config) -> Option<Vec<SaverPanel>> {
        let mut panels: Vec<SaverPanel> = config
            .screensaver
            .shown_panels()
            .map(|(_, p)| p.clone())
            .collect();
        match self {
            PanelEdit::Size { index, name, size } => {
                let p = panels.get_mut(*index).filter(|p| p.panel == *name)?;
                p.size = *size;
            }
            PanelEdit::Remove { index, name } => {
                panels.get(*index).filter(|p| p.panel == *name)?;
                panels.remove(*index);
            }
            PanelEdit::Add(name) => {
                let dist = |s: &(f32, f32)| {
                    panels
                        .iter()
                        .map(|p| (p.x.get() - s.0).powi(2) + (p.y.get() - s.1).powi(2))
                        .fold(f32::MAX, f32::min)
                };
                let spot = SPOTS
                    .iter()
                    .copied()
                    .max_by(|a, b| dist(a).total_cmp(&dist(b)))
                    .unwrap_or((0.5, 0.5));
                panels.push(SaverPanel {
                    panel: name.clone(),
                    x: Fraction::clamped(spot.0),
                    y: Fraction::clamped(spot.1),
                    size: TileSize::Small,
                });
            }
        }
        Some(panels)
    }
}

impl PowerPage {
    /// Read the installed plugins that can show a tile or an animation.
    pub fn load_plugins(&mut self, lang: Lang) {
        use jantar_config::plugin_manifest::{Manifest, Place};
        self.plugins.clear();
        self.animations.clear();
        for p in jantar_xdg::catalog::installed() {
            let manifest = jantar_xdg::dirs::plugin_manifest(&p.path)
                .and_then(|file| std::fs::read_to_string(file).ok())
                .and_then(|text| Manifest::parse(&text).ok());
            let Some(m) = manifest else { continue };
            let title = match m.title.get(lang) {
                "" => p.name.clone(),
                title => title.to_owned(),
            };
            // An animation fills the monitor: it is no panel of the screensaver.
            if m.shows_on(Place::Screensaver) {
                self.animations.push((p.name, title));
            } else if m.shows_on(Place::Desktop) {
                self.plugins.push((p.name, title));
            }
        }
        self.animations.sort_by(|a, b| a.1.cmp(&b.1));
    }

    /// The built-in animations, then the installed plugins'. A chosen plugin that is not
    /// installed stays in the list, so that the page tells what the file says.
    fn animation_choices(
        &self,
        lang: Lang,
        chosen: &ScreensaverAnimation,
    ) -> Vec<Choice<ScreensaverAnimation>> {
        let choice = |value, label| Choice { value, label };
        let mut list = vec![
            choice(
                ScreensaverAnimation::None,
                tr(lang, Msg::AnimationNone).to_owned(),
            ),
            choice(
                ScreensaverAnimation::Drift,
                tr(lang, Msg::AnimationDrift).to_owned(),
            ),
        ];
        list.extend(
            self.animations
                .iter()
                .map(|(name, title)| choice(ScreensaverAnimation::Plugin(name.clone()), title.clone())),
        );
        if !list.iter().any(|c| c.value == *chosen) {
            let label = format!("{} ({})", chosen.name(), tr(lang, Msg::NotInstalled));
            list.push(choice(chosen.clone(), label));
        }
        list
    }

    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        // A panel is named with its place in the list, so that an edit made against a
        // file changed meanwhile (a panel dragged) does not touch another panel.
        let shown: Vec<&SaverPanel> = config.screensaver.shown_panels().map(|(_, p)| p).collect();
        match message {
            Message::Arrange => {
                tell_shell("screensaver-edit");
                None
            }
            Message::PanelSize(index, size) => Some(Write::SaverPanels(PanelEdit::Size {
                index,
                name: shown.get(index)?.panel.clone(),
                size,
            })),
            Message::PanelRemove(index) => Some(Write::SaverPanels(PanelEdit::Remove {
                index,
                name: shown.get(index)?.panel.clone(),
            })),
            Message::PanelAdd(name) => Some(Write::SaverPanels(PanelEdit::Add(name))),
            Message::Animation(a) => Some(Write::Str(&["screensaver", "animation"], a.name().to_owned())),
            Message::Preview => {
                tell_shell("screensaver");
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
        let animations = self.animation_choices(lang, &saver.animation);
        let animation = animations.iter().find(|c| c.value == saver.animation).cloned();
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
            labeled(
                t(Msg::ScreensaverAnimation),
                column![
                    pick_list(animations, animation, |c: Choice<ScreensaverAnimation>| {
                        Message::Animation(c.value)
                    })
                    .width(260),
                    text(t(Msg::AnimationMore)).size(12).style(text::secondary),
                ]
                .spacing(8)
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
            text(t(Msg::SaverPanels)).size(18),
            self.panels_view(config, lang),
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

impl PowerPage {
    /// The screensaver's panels: each with its size and Remove, then Add and Arrange.
    fn panels_view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let sizes: Vec<Choice<TileSize>> = [
            (TileSize::Small, Msg::SizeSmall),
            (TileSize::Medium, Msg::SizeMedium),
            (TileSize::Large, Msg::SizeLarge),
        ]
        .into_iter()
        .map(|(value, m)| Choice {
            value,
            label: t(m).to_owned(),
        })
        .collect();
        let shown: Vec<&SaverPanel> = config.screensaver.shown_panels().map(|(_, p)| p).collect();
        let mut list = column![].spacing(8);
        for (i, p) in shown.iter().enumerate() {
            let mut label = self.panel_label(lang, &p.panel);
            if !jantar_config::SAVER_PANELS.contains(&p.panel.as_str())
                && !self.plugins.iter().any(|(n, _)| *n == p.panel)
            {
                label = format!("{label} ({})", t(Msg::NotInstalled));
            }
            let now = sizes.iter().find(|c| c.value == p.size).cloned();
            list = list.push(
                row![
                    text(label).width(ILength::Fill),
                    pick_list(sizes.clone(), now, move |c: Choice<TileSize>| Message::PanelSize(
                        i, c.value
                    ))
                    .width(140),
                    button(text(t(Msg::Remove)).size(12))
                        .style(button::text)
                        .on_press(Message::PanelRemove(i)),
                ]
                .spacing(12)
                .align_y(iced::Center),
            );
        }
        let unused: Vec<Choice<String>> = jantar_config::SAVER_PANELS
            .iter()
            .map(|n| (*n).to_owned())
            .chain(self.plugins.iter().map(|(n, _)| n.clone()))
            .filter(|n| !shown.iter().any(|p| p.panel == *n))
            .map(|n| Choice {
                label: self.panel_label(lang, &n),
                value: n,
            })
            .collect();
        column![
            list,
            row![
                pick_list(unused, None::<Choice<String>>, |c: Choice<String>| {
                    Message::PanelAdd(c.value)
                })
                .placeholder(t(Msg::AddPanel)),
                button(text(t(Msg::ArrangePanels))).on_press(Message::Arrange),
            ]
            .spacing(12)
            .align_y(iced::Center),
            text(t(Msg::SaverPanelsHelp)).size(12).style(text::secondary),
        ]
        .spacing(12)
        .into()
    }

    fn panel_label(&self, lang: Lang, name: &str) -> String {
        let m = match name {
            "clock" => Msg::Clock,
            "date" => Msg::PanelDate,
            "calendar" => Msg::PanelCalendar,
            "battery" => Msg::WBattery,
            _ => {
                return self
                    .plugins
                    .iter()
                    .find(|(n, _)| n == name)
                    .map_or_else(|| name.to_owned(), |(_, title)| title.clone());
            }
        };
        tr(lang, m).to_owned()
    }
}

/// Ask the running shell to show the screensaver: `command` is "screensaver" (the
/// preview) or "screensaver-edit" (to place the panels).
fn tell_shell(command: &str) {
    use std::io::Write as _;
    let Some(path) = jantar_config::runtime_file("jantar", "sock") else {
        return;
    };
    if let Ok(mut s) = std::os::unix::net::UnixStream::connect(path) {
        let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let _ = s.write_all(format!("{command}\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_to_choose() {
        let page = PowerPage {
            animations: vec![("sand".into(), "Falling sand".into())],
            ..PowerPage::default()
        };
        let labels = |chosen| {
            let list = page.animation_choices(Lang::En, &chosen);
            assert!(list.iter().any(|c| c.value == chosen));
            list.into_iter().map(|c| c.label).skip(2).collect::<Vec<_>>()
        };
        assert_eq!(
            labels(ScreensaverAnimation::Plugin("sand".into())),
            ["Falling sand"]
        );
        assert_eq!(
            labels(ScreensaverAnimation::Plugin("gone".into())),
            ["Falling sand", "gone (not installed)"]
        );
    }

    #[test]
    fn changes_become_writes() {
        let mut page = PowerPage::default();
        let config = Config::default();
        let mut page_update = |m| page.update(m, &config);
        assert_eq!(
            page_update(Message::LockBeforeSleep(false)),
            Some(Write::Bool(&["power", "lock_before_sleep"], false))
        );
        assert_eq!(page_update(Message::Drag(Slider::Lock, 0.3)), None);
        assert_eq!(
            page_update(Message::Release),
            Some(Write::Int(&["power", "lock_after"], 0))
        );
        page_update(Message::Drag(Slider::Dim, 0.6000001));
        assert_eq!(
            page_update(Message::Release),
            Some(Write::Float(&["screensaver", "dim"], 0.6))
        );
        assert_eq!(
            page_update(Message::Animation(ScreensaverAnimation::Drift)),
            Some(Write::Str(&["screensaver", "animation"], "drift".into()))
        );
        page_update(Message::Drag(Slider::Critical, 7.0));
        assert_eq!(
            page_update(Message::Release),
            Some(Write::Int(&["panel", "widget", "battery", "critical"], 7))
        );
    }

    #[test]
    fn panels_are_added_resized_and_removed() {
        let config = Config::default();
        let edit = |m: Message, config: &Config| match PowerPage::default().update(m, config) {
            Some(Write::SaverPanels(e)) => e,
            other => panic!("{other:?}"),
        };
        let names = |p: Option<Vec<SaverPanel>>| {
            p.unwrap_or_default()
                .iter()
                .map(|p| (p.panel.clone(), p.size))
                .collect::<Vec<_>>()
        };
        // The defaults (clock, weather) and the new one in a free corner.
        let added = edit(Message::PanelAdd("calendar".into()), &config).apply(&config);
        let Some(added) = added else { panic!("no panels") };
        assert_eq!(added.len(), 3);
        assert_eq!((added[2].x.get(), added[2].y.get()), (0.85, 0.8));
        assert_eq!(
            names(edit(Message::PanelSize(1, TileSize::Large), &config).apply(&config)),
            [
                ("clock".into(), TileSize::Large),
                ("weather".into(), TileSize::Large)
            ]
        );
        assert_eq!(
            names(edit(Message::PanelRemove(0), &config).apply(&config)),
            [("weather".into(), TileSize::Medium)]
        );
        assert!(
            PowerPage::default()
                .update(Message::PanelRemove(5), &config)
                .is_none()
        );
        // The list changed in the file since: the edit does not touch another panel.
        let remove_clock = edit(Message::PanelRemove(0), &config);
        let changed = jantar_config::parse("[[screensaver.panels]]\npanel = \"date\"\n").map(|l| l.config);
        let Ok(changed) = changed else { panic!("parse") };
        assert!(remove_clock.apply(&changed).is_none());
        // The clock hidden by `clock = false` (0.9) goes.
        let old = jantar_config::parse("[screensaver]\nclock = false\n").map(|l| l.config);
        let Ok(old) = old else { panic!("parse") };
        assert_eq!(
            names(edit(Message::PanelRemove(0), &old).apply(&old)),
            Vec::<(String, TileSize)>::new()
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
