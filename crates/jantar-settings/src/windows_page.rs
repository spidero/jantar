//! The "Windows" part of the appearance page: how labwc draws windows (`[windows]`): in
//! Jantar's colors or with an installed labwc/Openbox theme, the corners, the shadows and
//! where the title sits. The shell writes labwc's files from it and labwc applies them at
//! once.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use iced::widget::{checkbox, column, container, pick_list, row, slider, text};
use iced::{Element, Length, Theme};
use jantar_config::{Config, Lang, TitleAlign, WINDOWS_THEME_JANTAR, WINDOWS_THEME_LABWC, ZoneSet};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

/// An entry of the theme list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeChoice {
    pub id: String,
    label: String,
}

impl fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignChoice {
    pub align: TitleAlign,
    lang: Lang,
}

impl fmt::Display for AlignChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = match self.align {
            TitleAlign::Left => Msg::WindowsAlignLeft,
            TitleAlign::Center => Msg::WindowsAlignCenter,
            TitleAlign::Right => Msg::WindowsAlignRight,
        };
        f.write_str(tr(self.lang, m))
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Theme(ThemeChoice),
    Radius(f32),
    Release,
    Shadows(bool),
    Align(AlignChoice),
    Zones(ZoneSet, bool),
}

#[derive(Default)]
pub struct WindowsPage {
    /// The corner radius while its slider is dragged.
    dragged: Option<f32>,
    /// Installed labwc and Openbox themes, found once.
    installed: OnceCell<Vec<String>>,
}

/// Names of the installed themes labwc can use: `themes/<name>/labwc/themerc` or
/// `themes/<name>/openbox-3/themerc` in the data directories, and `~/.themes`.
fn installed_themes() -> Vec<String> {
    let mut roots: Vec<PathBuf> = jantar_xdg::dirs::all_data_dirs()
        .into_iter()
        .map(|d| d.join("themes"))
        .collect();
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".themes"));
    }
    let mut names = BTreeSet::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let usable = ["labwc", "openbox-3"]
                .iter()
                .any(|sub| dir.join(sub).join("themerc").is_file());
            if usable && let Some(name) = entry.file_name().to_str() {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

impl WindowsPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        match message {
            Message::Theme(c) => Some(Write::Str(&["windows", "theme"], c.id)),
            Message::Radius(v) => {
                self.dragged = Some(v);
                None
            }
            Message::Release => {
                let v = self.dragged.take()?;
                Some(Write::Int(&["windows", "corner_radius"], v.round() as i64))
            }
            Message::Shadows(on) => Some(Write::Bool(&["windows", "shadows"], on)),
            Message::Zones(set, on) => {
                let now = &config.windows.zones;
                let list = ZoneSet::ALL
                    .into_iter()
                    .filter(|s| if *s == set { on } else { now.contains(s) })
                    .map(|s| s.name().to_owned())
                    .collect();
                Some(Write::List(&["windows", "zones"], list))
            }
            Message::Align(a) => Some(Write::Str(&["windows", "title_align"], a.align.name().into())),
        }
    }

    /// The theme list: Jantar's colors, labwc's own look, then the installed themes.
    fn choices(&self, lang: Lang) -> Vec<ThemeChoice> {
        let installed = self.installed.get_or_init(installed_themes);
        let mut list = vec![
            ThemeChoice {
                id: WINDOWS_THEME_JANTAR.into(),
                label: tr(lang, Msg::WindowsThemeJantar).into(),
            },
            ThemeChoice {
                id: WINDOWS_THEME_LABWC.into(),
                label: tr(lang, Msg::WindowsThemeLabwc).into(),
            },
        ];
        list.extend(installed.iter().map(|name| ThemeChoice {
            id: name.clone(),
            label: name.clone(),
        }));
        list
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let w = &config.windows;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let mut choices = self.choices(lang);
        let id = if w.follows_theme() {
            WINDOWS_THEME_JANTAR
        } else {
            w.theme.as_str()
        };
        // A theme named in the file but not installed (any more) still shows as chosen.
        if !choices.iter().any(|c| c.id == id) {
            choices.push(ThemeChoice {
                id: id.into(),
                label: id.into(),
            });
        }
        let selected = choices.iter().find(|c| c.id == id).cloned();
        let radius = self.dragged.unwrap_or(w.corner_radius.get() as f32);
        let aligns: Vec<AlignChoice> = TitleAlign::ALL
            .iter()
            .map(|&align| AlignChoice { align, lang })
            .collect();
        column![
            text(t(Msg::Windows)).size(18),
            labeled(
                t(Msg::WindowsTheme),
                pick_list(choices, selected, Message::Theme)
                    .width(Length::Fill)
                    .into()
            ),
            labeled(
                t(Msg::WindowsCorners),
                row![
                    slider(0.0_f32..=16.0, radius, Message::Radius)
                        .step(1.0_f32)
                        .on_release(Message::Release)
                        .width(Length::Fill),
                    text(format!("{radius:.0} px")).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
                .into()
            ),
            labeled(
                t(Msg::WindowsTitle),
                pick_list(
                    aligns,
                    Some(AlignChoice {
                        align: w.title_align,
                        lang
                    }),
                    Message::Align
                )
                .width(200)
                .into()
            ),
            checkbox(w.shadows)
                .label(t(Msg::WindowsShadows))
                .on_toggle(Message::Shadows),
            text(t(Msg::WindowsHelp)).size(12).style(text::secondary),
            text(t(Msg::Zones)).size(18),
            row(ZoneSet::ALL.into_iter().map(|set| {
                let on = w.zones.contains(&set);
                let name = match set {
                    ZoneSet::Thirds => Msg::ZonesThirds,
                    ZoneSet::TwoThirds => Msg::ZonesTwoThirds,
                    ZoneSet::Quarters => Msg::ZonesQuarters,
                };
                column![
                    picture(set, on),
                    checkbox(on)
                        .label(t(name))
                        .on_toggle(move |on| Message::Zones(set, on)),
                ]
                .spacing(8)
                .into()
            }))
            .spacing(24),
            text(t(Msg::ZonesHelp)).size(12).style(text::secondary),
        ]
        .spacing(12)
        .into()
    }
}

/// A small screen divided into the set's zones.
fn picture<'a>(set: ZoneSet, on: bool) -> Element<'a, Message> {
    let part = move |share: u16| -> Element<'a, Message> {
        container(text(""))
            .width(Length::FillPortion(share))
            .height(Length::Fill)
            .style(move |theme: &Theme| {
                let p = theme.extended_palette();
                let color = if on {
                    p.primary.base.color
                } else {
                    p.background.strong.color
                };
                container::Style {
                    background: Some(color.scale_alpha(if on { 0.55 } else { 0.8 }).into()),
                    border: iced::border::rounded(2),
                    ..Default::default()
                }
            })
            .into()
    };
    let line = |shares: &[u16]| {
        row(shares.iter().map(|s| part(*s)))
            .spacing(3)
            .height(Length::Fill)
    };
    let zones = match set {
        ZoneSet::Thirds => column![line(&[1, 1, 1])],
        ZoneSet::TwoThirds => column![line(&[2, 1])],
        ZoneSet::Quarters => column![line(&[1, 1]), line(&[1, 1])],
    };
    container(zones.spacing(3))
        .padding(3)
        .width(112)
        .height(63)
        .style(container::bordered_box)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes() {
        let mut page = WindowsPage::default();
        let c = Config::default();
        assert_eq!(page.update(Message::Radius(4.6), &c), None);
        assert_eq!(
            page.update(Message::Release, &c),
            Some(Write::Int(&["windows", "corner_radius"], 5))
        );
        assert_eq!(page.update(Message::Release, &c), None);
        assert_eq!(
            page.update(
                Message::Align(AlignChoice {
                    align: TitleAlign::Left,
                    lang: Lang::En
                }),
                &c
            ),
            Some(Write::Str(&["windows", "title_align"], "left".into()))
        );
        assert_eq!(
            page.update(Message::Zones(ZoneSet::Thirds, false), &c),
            Some(Write::List(
                &["windows", "zones"],
                vec!["two-thirds".into(), "quarters".into()]
            ))
        );
    }
}
