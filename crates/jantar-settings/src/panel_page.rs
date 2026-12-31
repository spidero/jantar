//! The "Panel" page: where the panel is and how it looks, its widgets and their order,
//! the window list's options and the icon magnification.
//!
//! The page keeps only slider positions while they are dragged; everything else comes
//! from the configuration, and every change becomes one `Write` for `jantar.toml` (sliders
//! write when released, so the shell does not rebuild the panel at every step).

use iced::widget::{button, checkbox, column, pick_list, radio, row, slider, text};
use iced::{Element, Length as ILength};
use jantar_config::{Align, BUILTIN_WIDGETS, Config, Edge, Lang, Length, Outputs, TaskOutputs};

use crate::tr::{Msg, tr};

/// The sliders of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Size,
    Length,
    Opacity,
    TaskWidth,
    MagnifyScale,
    Radius,
    Blur,
    LogoSize,
    ClipCount,
    ClipMb,
}

#[derive(Debug, Clone)]
pub enum Message {
    Edge(Edge),
    Align(Align),
    AllOutputs(bool),
    Drag(Slider, f32),
    Release,
    /// Move the widget at this index one place earlier / later.
    Up(usize),
    Down(usize),
    Remove(usize),
    Add(WidgetName),
    Titles(bool),
    TasksHere(bool),
    HidePinned(bool),
    Magnify(bool),
    Line(bool),
    Autohide(bool),
    LauncherLabel(bool),
    LauncherFiles(bool),
    ClipImages(bool),
}

/// A value for `jantar.toml`.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    Str(&'static [&'static str], String),
    Int(&'static [&'static str], i64),
    Float(&'static [&'static str], f64),
    Bool(&'static [&'static str], bool),
    List(&'static [&'static str], Vec<String>),
    /// Take a key (and a table, with all in it) out of the file.
    Remove(&'static [&'static str]),
    /// Several strings in one write (values that belong together).
    Strs(Vec<(&'static [&'static str], String)>),
    /// Several writes of any kind at once.
    Batch(Vec<Write>),
    /// A change to `[[screensaver.panels]]`, made on the list in the file.
    SaverPanels(crate::power_page::PanelEdit),
    /// `[accessibility] high_contrast`; off also drops a "contrast" scheme chosen by itself.
    HighContrast(bool),
    /// The on-screen keyboard's button on the panel or off it.
    ScreenKeyboard(bool),
    /// The user's own terminal scheme `[term.schemes.<id>]` (None removes it), and the
    /// scheme to use afterwards.
    TermScheme {
        id: String,
        scheme: Option<jantar_config::TermScheme>,
        select: Option<String>,
    },
}

impl Write {
    pub fn apply(self, d: &mut jantar_config::edit::ConfigDoc) {
        self.apply_at(d, &|k| k.iter().map(|s| (*s).to_string()).collect());
    }

    /// Apply with every key path changed by `at` first (e.g. a wallpaper setting moved
    /// under one monitor's table).
    pub fn apply_at(self, d: &mut jantar_config::edit::ConfigDoc, at: &dyn Fn(&[&str]) -> Vec<String>) {
        let keys = |k: &[&str]| at(k);
        fn refs(k: &[String]) -> Vec<&str> {
            k.iter().map(String::as_str).collect()
        }
        match self {
            Write::Str(k, v) => d.set(&refs(&keys(k)), v),
            Write::Int(k, v) => d.set(&refs(&keys(k)), v),
            Write::Float(k, v) => d.set(&refs(&keys(k)), v),
            Write::Bool(k, v) => d.set(&refs(&keys(k)), v),
            Write::List(k, v) => d.set_strings(&refs(&keys(k)), &v),
            Write::Remove(k) => d.remove(&refs(&keys(k))),
            Write::Batch(list) => {
                for w in list {
                    w.apply_at(d, at);
                }
            }
            Write::Strs(list) => {
                for (k, v) in list {
                    d.set(&refs(&keys(k)), v);
                }
            }
            Write::SaverPanels(edit) => {
                let Ok(config) = d.config() else { return };
                // None: the list changed meanwhile and the edit no longer fits it.
                let Some(panels) = edit.apply(&config) else { return };
                d.set_saver_panels(&panels);
                // The list holds the clock now (`clock = false` of 0.9 hid it).
                if !config.screensaver.clock {
                    d.set(&["screensaver", "clock"], true);
                }
            }
            Write::HighContrast(true) => d.set(&["accessibility", "high_contrast"], true),
            Write::HighContrast(false) => {
                d.remove(&["accessibility", "high_contrast"]);
                if d.config()
                    .is_ok_and(|c| c.theme.scheme == jantar_config::Scheme::Contrast)
                {
                    d.remove(&["theme", "scheme"]);
                }
            }
            Write::ScreenKeyboard(on) => {
                let Ok(config) = d.config() else { return };
                let mut w = config.panel.widgets;
                let had = w.iter().any(|x| x == SCREEN_KEYBOARD);
                if on && !had {
                    let right = crate::plugins_page::RIGHT_END;
                    let at = w.iter().position(|x| right.contains(&x.as_str()));
                    w.insert(at.unwrap_or(w.len()), SCREEN_KEYBOARD.into());
                } else if !on && had {
                    w.retain(|x| x != SCREEN_KEYBOARD);
                } else {
                    return;
                }
                d.set_strings(WIDGETS, &w);
            }
            Write::TermScheme { id, scheme, select } => {
                d.set_term_scheme(&id, scheme.as_ref());
                if let Some(select) = select {
                    d.set(&["term", "colors"], select);
                }
            }
        }
    }
}

/// A widget name with its translated label, for the "Add" list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetName {
    pub name: String,
    label: String,
}

impl std::fmt::Display for WidgetName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Default)]
pub struct PanelPage {
    dragged: Option<(Slider, f32)>,
}

const WIDGETS: &[&str] = &["panel", "widgets"];
/// The widget that shows the on-screen keyboard.
pub const SCREEN_KEYBOARD: &str = "screen-keyboard";

impl PanelPage {
    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        let p = &config.panel;
        let widgets = || p.widgets.clone();
        match message {
            Message::Edge(e) => Some(Write::Str(&["panel", "edge"], edge_str(e).into())),
            Message::Align(a) => Some(Write::Str(&["panel", "align"], align_str(a).into())),
            Message::AllOutputs(all) => Some(Write::Str(
                &["panel", "outputs"],
                if all { "all" } else { "primary" }.into(),
            )),
            Message::Drag(s, v) => {
                self.dragged = Some((s, v));
                None
            }
            Message::Release => {
                let (s, v) = self.dragged.take()?;
                Some(match s {
                    Slider::Size => Write::Int(&["panel", "size"], v.round() as i64),
                    Slider::Length => Write::Str(&["panel", "length"], format!("{}%", v.round())),
                    Slider::Opacity => {
                        Write::Float(&["panel", "opacity"], f64::from((v * 100.0).round() / 100.0))
                    }
                    Slider::TaskWidth => {
                        Write::Int(&["panel", "widget", "tasklist", "max_width"], v.round() as i64)
                    }
                    Slider::Radius => Write::Int(&["panel", "radius"], v.round() as i64),
                    Slider::Blur => Write::Int(&["panel", "blur"], v.round() as i64),
                    Slider::LogoSize => {
                        Write::Int(&["panel", "widget", "launcher", "size"], v.round() as i64)
                    }
                    Slider::ClipCount => {
                        Write::Int(&["panel", "widget", "clipboard", "max_images"], v.round() as i64)
                    }
                    Slider::ClipMb => {
                        Write::Int(&["panel", "widget", "clipboard", "max_mb"], v.round() as i64)
                    }
                    Slider::MagnifyScale => Write::Float(
                        &["panel", "magnify", "scale"],
                        f64::from((v * 10.0).round() / 10.0),
                    ),
                })
            }
            Message::Up(i) if i > 0 && i < p.widgets.len() => {
                let mut w = widgets();
                w.swap(i - 1, i);
                Some(Write::List(WIDGETS, w))
            }
            Message::Down(i) if i + 1 < p.widgets.len() => {
                let mut w = widgets();
                w.swap(i, i + 1);
                Some(Write::List(WIDGETS, w))
            }
            Message::Remove(i) if i < p.widgets.len() => {
                let mut w = widgets();
                w.remove(i);
                Some(Write::List(WIDGETS, w))
            }
            Message::Add(name) => {
                let mut w = widgets();
                // Before the spacer's right part: after the last widget left of the
                // clock area is a guess; at the end is predictable.
                w.push(name.name);
                Some(Write::List(WIDGETS, w))
            }
            Message::Titles(on) => Some(Write::Bool(&["panel", "widget", "tasklist", "titles"], on)),
            Message::TasksHere(on) => Some(Write::Str(
                &["panel", "widget", "tasklist", "outputs"],
                if on { "current" } else { "all" }.into(),
            )),
            Message::HidePinned(on) => Some(Write::Bool(&["panel", "widget", "tasklist", "hide_pinned"], on)),
            Message::Magnify(on) => Some(Write::Bool(&["panel", "magnify", "enabled"], on)),
            Message::Line(on) => Some(Write::Bool(&["panel", "line"], on)),
            Message::Autohide(on) => Some(Write::Bool(&["panel", "autohide"], on)),
            Message::LauncherLabel(on) => Some(Write::Bool(&["panel", "widget", "launcher", "label"], on)),
            Message::LauncherFiles(on) => Some(Write::Bool(&["panel", "widget", "launcher", "files"], on)),
            Message::ClipImages(on) => Some(Write::Bool(&["panel", "widget", "clipboard", "images"], on)),
            Message::Up(_) | Message::Down(_) | Message::Remove(_) => None,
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
        let p = &config.panel;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let with_value =
            |s: Slider, range: std::ops::RangeInclusive<f32>, step: f32, saved: f32, shown: String| {
                let v = self.value(s, saved);
                row![
                    slider(range, v, move |v| Message::Drag(s, v))
                        .step(step)
                        .on_release(Message::Release)
                        .width(ILength::Fill),
                    text(shown).width(64),
                ]
                .spacing(12)
                .align_y(iced::Center)
            };

        let edges = [
            (Edge::Bottom, Msg::EdgeBottom),
            (Edge::Top, Msg::EdgeTop),
            (Edge::Left, Msg::EdgeLeft),
            (Edge::Right, Msg::EdgeRight),
        ]
        .into_iter()
        .fold(row![].spacing(16), |r, (e, m)| {
            r.push(radio(t(m), e, Some(p.edge), Message::Edge))
        });

        let size = self.value(Slider::Size, p.size.get() as f32);
        let size = with_value(
            Slider::Size,
            24.0..=96.0,
            1.0,
            p.size.get() as f32,
            format!("{size:.0} px"),
        );

        let percent = match p.length {
            Length::Percent(v) => v,
            Length::Px(_) => 100.0,
        };
        let shown_len = self.value(Slider::Length, percent);
        let length = with_value(
            Slider::Length,
            20.0..=100.0,
            5.0,
            percent,
            format!("{shown_len:.0}%"),
        );
        let aligns = [
            (Align::Start, Msg::AlignStart),
            (Align::Center, Msg::AlignCenter),
            (Align::End, Msg::AlignEnd),
        ]
        .into_iter()
        .fold(row![].spacing(16), |r, (a, m)| {
            r.push(radio(t(m), a, Some(p.align), Message::Align))
        });
        let length = column![length, aligns].spacing(8);

        let opacity = self.value(Slider::Opacity, p.opacity.get());
        let opacity = with_value(
            Slider::Opacity,
            0.3..=1.0,
            0.05,
            p.opacity.get(),
            format!("{:.0}%", opacity * 100.0),
        );
        let radius = self.value(Slider::Radius, p.radius.get() as f32);
        let corners = with_value(
            Slider::Radius,
            0.0..=24.0,
            1.0,
            p.radius.get() as f32,
            format!("{radius:.0} px"),
        );
        let blur = self.value(Slider::Blur, p.blur.get() as f32);
        let blur = with_value(
            Slider::Blur,
            0.0..=24.0,
            1.0,
            p.blur.get() as f32,
            if blur < 0.5 {
                "—".to_owned()
            } else {
                format!("{blur:.0} px")
            },
        );
        let look = column![
            checkbox(p.line)
                .label(t(Msg::AccentLine))
                .on_toggle(Message::Line),
            checkbox(p.autohide)
                .label(t(Msg::Autohide))
                .on_toggle(Message::Autohide),
        ]
        .spacing(8);
        let l = &p.widget.launcher;
        let logo = self.value(Slider::LogoSize, l.size.get() as f32);
        let launcher = column![
            row![
                text(t(Msg::LogoSize)),
                with_value(
                    Slider::LogoSize,
                    16.0..=96.0,
                    2.0,
                    l.size.get() as f32,
                    format!("{logo:.0} px")
                ),
            ]
            .spacing(12)
            .align_y(iced::Center),
            checkbox(l.label)
                .label(t(Msg::LauncherLabel))
                .on_toggle(Message::LauncherLabel),
            checkbox(l.files)
                .label(t(Msg::LauncherFiles))
                .on_toggle(Message::LauncherFiles),
        ]
        .spacing(8);
        let outputs = checkbox(p.outputs == Outputs::All)
            .label(t(Msg::AllDisplays))
            .on_toggle(Message::AllOutputs);

        // Widgets in order, with buttons to move and remove them.
        let n = p.widgets.len();
        let list = p
            .widgets
            .iter()
            .enumerate()
            .fold(column![].spacing(4), |col, (i, name)| {
                let small = |label: &'a str, msg: Option<Message>| {
                    button(text(label))
                        .padding([2, 10])
                        .style(button::secondary)
                        .on_press_maybe(msg)
                };
                col.push(
                    row![
                        text(widget_label(lang, name)).width(ILength::Fill),
                        small("↑", (i > 0).then_some(Message::Up(i))),
                        small("↓", (i + 1 < n).then_some(Message::Down(i))),
                        small("✕", Some(Message::Remove(i))),
                    ]
                    .spacing(6)
                    .align_y(iced::Center),
                )
            });
        // Each built-in widget and installed plugin once, the spacer any number of times.
        let plugins = jantar_xdg::dirs::list_plugins();
        let addable: Vec<WidgetName> = BUILTIN_WIDGETS
            .iter()
            .copied()
            .chain(
                plugins
                    .iter()
                    .map(String::as_str)
                    .filter(|n| !BUILTIN_WIDGETS.contains(n)),
            )
            .filter(|w| *w == "spacer" || !p.widgets.iter().any(|x| x == w))
            .map(|w| WidgetName {
                name: w.to_owned(),
                label: widget_label(lang, w),
            })
            .collect();
        let add = pick_list(addable, None::<WidgetName>, Message::Add).placeholder(t(Msg::AddWidget));
        let widgets = column![list, add].spacing(10);

        let tl = &p.widget.tasklist;
        let width = self.value(Slider::TaskWidth, tl.max_width.get() as f32);
        let tasklist = column![
            checkbox(tl.titles)
                .label(t(Msg::ShowTitles))
                .on_toggle(Message::Titles),
            checkbox(tl.outputs == TaskOutputs::Current)
                .label(t(Msg::TasksHere))
                .on_toggle(Message::TasksHere),
            checkbox(tl.hide_pinned)
                .label(t(Msg::HidePinned))
                .on_toggle(Message::HidePinned),
            row![
                text(t(Msg::ButtonWidth)),
                with_value(
                    Slider::TaskWidth,
                    80.0..=400.0,
                    10.0,
                    tl.max_width.get() as f32,
                    format!("{width:.0} px")
                ),
            ]
            .spacing(12)
            .align_y(iced::Center),
        ]
        .spacing(8);

        let c = &p.widget.clipboard;
        let mut clipboard = column![
            checkbox(c.images)
                .label(t(Msg::ClipImages))
                .on_toggle(Message::ClipImages),
        ]
        .spacing(8);
        if c.images {
            let count = self.value(Slider::ClipCount, c.max_images.get() as f32);
            let mb = self.value(Slider::ClipMb, c.max_mb.get() as f32);
            clipboard = clipboard
                .push(
                    row![
                        text(t(Msg::ClipCount)).width(140),
                        with_value(
                            Slider::ClipCount,
                            1.0..=10.0,
                            1.0,
                            c.max_images.get() as f32,
                            format!("{count:.0}")
                        ),
                    ]
                    .spacing(12)
                    .align_y(iced::Center),
                )
                .push(
                    row![
                        text(t(Msg::ClipMb)).width(140),
                        with_value(
                            Slider::ClipMb,
                            5.0..=200.0,
                            5.0,
                            c.max_mb.get() as f32,
                            format!("{mb:.0} MB")
                        ),
                    ]
                    .spacing(12)
                    .align_y(iced::Center),
                );
        }

        let m = &p.magnify;
        let scale = self.value(Slider::MagnifyScale, m.scale.get());
        let magnify = column![
            checkbox(m.enabled)
                .label(t(Msg::MagnifyOn))
                .on_toggle(Message::Magnify),
            with_value(
                Slider::MagnifyScale,
                1.2..=2.5,
                0.1,
                m.scale.get(),
                format!("{scale:.1}×")
            ),
        ]
        .spacing(8);

        column![
            text(t(Msg::Panel)).size(22),
            iced::widget::rule::horizontal(1),
            labeled(t(Msg::Edge), edges.into()),
            labeled(t(Msg::Thickness), size.into()),
            labeled(t(Msg::PanelLength), length.into()),
            labeled(t(Msg::Opacity), opacity.into()),
            labeled(t(Msg::Corners), corners.into()),
            labeled(t(Msg::Blur), blur.into()),
            labeled("", look.into()),
            labeled(t(Msg::Displays), outputs.into()),
            labeled(t(Msg::Widgets), widgets.into()),
            labeled(t(Msg::LauncherButton), launcher.into()),
            labeled(t(Msg::WindowList), tasklist.into()),
            labeled(t(Msg::WClipboard), clipboard.into()),
            labeled(t(Msg::Magnify), magnify.into()),
        ]
        .spacing(16)
        .into()
    }
}

pub fn edge_str(e: Edge) -> &'static str {
    match e {
        Edge::Bottom => "bottom",
        Edge::Top => "top",
        Edge::Left => "left",
        Edge::Right => "right",
    }
}

fn align_str(a: Align) -> &'static str {
    match a {
        Align::Start => "start",
        Align::Center => "center",
        Align::End => "end",
    }
}

/// A widget's name as the user reads it; other names are plugins ("cpu (plugin)").
pub fn widget_label(lang: Lang, name: &str) -> String {
    let m = match name {
        "launcher" => Msg::WLauncher,
        "pinned" => Msg::WPinned,
        "tasklist" => Msg::WTasklist,
        "spacer" => Msg::WSpacer,
        "network" => Msg::WNetwork,
        "battery" => Msg::WBattery,
        "desktops" => Msg::WDesktops,
        "volume" => Msg::WVolume,
        "bluetooth" => Msg::WBluetooth,
        "clipboard" => Msg::WClipboard,
        "disks" => Msg::WDisks,
        "screen-keyboard" => Msg::WKeyboard,
        "notifications" => Msg::Notifications,
        "tray" => Msg::WTray,
        "clock" => Msg::Clock,
        _ if jantar_config::is_plugin_name(name) => return format!("{name} ({})", tr(lang, Msg::WPlugin)),
        _ => Msg::WUnknown,
    };
    tr(lang, m).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_order_changes_by_one_place() {
        let config = Config::default();
        let mut page = PanelPage::default();
        let Some(Write::List(_, w)) = page.update(Message::Down(0), &config) else {
            panic!("no write");
        };
        assert_eq!(w[..2], ["pinned", "launcher"]);
        // The last one cannot go further, the first one not earlier.
        let last = config.panel.widgets.len() - 1;
        assert_eq!(page.update(Message::Down(last), &config), None);
        assert_eq!(page.update(Message::Up(0), &config), None);
        // Sliders write once, when released.
        assert_eq!(page.update(Message::Drag(Slider::Size, 52.4), &config), None);
        assert_eq!(
            page.update(Message::Release, &config),
            Some(Write::Int(&["panel", "size"], 52))
        );
        assert_eq!(page.update(Message::Release, &config), None);
    }
}
