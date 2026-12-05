//! The settings window: state, messages and the "Wallpaper" page.
//!
//! Every change is written to `jantar.toml` at once (no "Apply"); the shell picks it up
//! through its file watcher. Text fields are written only when their value is usable
//! (an existing file or directory, a valid interval or color), so typing a path does
//! not flash the desktop through intermediate states.

use std::fmt;
use std::path::{Path, PathBuf};

use iced::widget::{
    button, checkbox, column, container, image, pick_list, radio, row, rule, scrollable, slider, space, text,
    text_input,
};
use iced::{Background, Border, Color as IColor, Element, Length, Task, Theme, theme::Palette};
use jantar_config::{Color, Config, Fit, Lang, Transition, WallpaperMode};

use crate::displays_page::{self, DisplaysPage};
use crate::panel_page::{self, PanelPage};
use crate::portal::{self, Kind};
use crate::thumbs::{self, Rgba};
use crate::tr::{Msg, tr};
use jantar_config::edit::ConfigDoc;

/// Pages of the window, listed in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Wallpaper,
    Displays,
    Panel,
    Clock,
}

/// Ready-made clock formats: (strftime, label).
const CLOCK_PRESETS: [(&str, Msg); 5] = [
    ("%H:%M", Msg::Clock24),
    ("%H:%M:%S", Msg::Clock24Seconds),
    ("%I:%M %p", Msg::Clock12),
    ("%d.%m %H:%M", Msg::ClockDate),
    ("%d.%m.%Y %H:%M", Msg::ClockFullDate),
];

pub struct App {
    page: Page,
    displays: DisplaysPage,
    panel: PanelPage,
    doc: ConfigDoc,
    config: Config,
    lang: Lang,
    /// Text fields as typed (may be invalid or not written yet).
    image: String,
    /// The clock format as typed.
    clock: String,
    /// A ClockTick is pending.
    ticking: bool,
    dir: String,
    interval: String,
    color: String,
    /// Placeholder of the directory field: the slideshow directory used when it is empty.
    dir_hint: String,
    status: Status,
    gallery: Gallery,
    /// Transition time while the slider is dragged; written when it is released.
    dragged_ms: Option<u32>,
}

/// Thumbnails of the slideshow directory: pick a wallpaper by clicking it.
#[derive(Default)]
struct Gallery {
    dir: Option<PathBuf>,
    /// Bumped on every reload, so late results for an old directory are ignored.
    generation: u64,
    items: Vec<(PathBuf, Thumb)>,
    /// Index of the next thumbnail to decode.
    next: usize,
}

enum Thumb {
    Loading,
    Ready(image::Handle),
    Failed,
}

/// At most this many thumbnails are decoded (a huge directory should not stall the window).
const GALLERY_MAX: usize = 120;
/// Thumbnails decoded at once: enough to fill the gallery quickly, few enough that the
/// decode buffers of large photos do not pile up in memory.
const THUMBS_IN_FLIGHT: usize = 2;

#[derive(Debug, Clone, PartialEq)]
enum Status {
    Idle,
    Saved,
    /// A field's value is not usable yet; shown under the field, nothing written.
    Field(Field, String),
    /// Writing or validating the file failed.
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Image,
    Dir,
    Interval,
    Color,
    Clock,
}

#[derive(Debug, Clone)]
pub enum Message {
    Page(Page),
    Displays(displays_page::Message),
    Panel(panel_page::Message),
    /// One of `CLOCK_PRESETS`.
    ClockPreset(usize),
    ClockText(String),
    /// A second passed (only while the clock page is shown: its previews follow).
    ClockTick,
    Mode(WallpaperMode),
    Fit(Choice<Fit>),
    Swatch(Color),
    ColorText(String),
    Image(String),
    Dir(String),
    Interval(String),
    Transition(Choice<Transition>),
    TransitionMs(u32),
    TransitionMsReleased,
    Shuffle(bool),
    /// A thumbnail was clicked: use that image as the single wallpaper.
    Pick(PathBuf),
    Thumb(u64, usize, Result<Rgba, String>),
    /// "Choose…": open the portal's file dialog.
    Browse(Kind),
    Chosen(Kind, Result<Option<PathBuf>, String>),
}

/// A value with its translated label, for pick lists.
#[derive(Debug, Clone, Copy)]
pub struct Choice<T> {
    value: T,
    label: &'static str,
}

impl<T: PartialEq> PartialEq for Choice<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl<T> fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

/// Wallpaper background colors offered as swatches (warm darks matching the theme first).
const SWATCHES: [Color; 8] = [
    Color::rgb(0x3a, 0x2c, 0x1e),
    Color::rgb(0x1c, 0x16, 0x10),
    Color::rgb(0x4a, 0x30, 0x12),
    Color::rgb(0x10, 0x10, 0x10),
    Color::rgb(0x2b, 0x2f, 0x36),
    Color::rgb(0x14, 0x24, 0x3a),
    Color::rgb(0x1e, 0x33, 0x26),
    Color::rgb(0x3b, 0x1c, 0x24),
];

fn icolor(c: Color) -> IColor {
    IColor::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

impl App {
    /// The initial state and the task that loads the thumbnails.
    pub fn boot(doc: ConfigDoc, config: Config, lang: Lang, page: Page) -> (Self, Task<Message>) {
        let mut app = Self::new(doc, config, lang);
        let gallery = app.load_gallery();
        let page = app.update(Message::Page(page));
        (app, Task::batch([gallery, page]))
    }

    pub fn new(doc: ConfigDoc, config: Config, lang: Lang) -> Self {
        let w = &config.wallpaper;
        Self {
            page: Page::Wallpaper,
            displays: DisplaysPage::default(),
            panel: PanelPage::default(),
            image: w.image.clone(),
            clock: config.panel.widget.clock.format.as_str().to_string(),
            ticking: false,
            dir: w.slideshow.dir.clone(),
            interval: w.slideshow.interval.to_string(),
            color: w.color.to_string(),
            dir_hint: format!("{}{}", tr(lang, Msg::DirHint), default_slideshow_dir()),
            doc,
            config,
            lang,
            status: Status::Idle,
            gallery: Gallery::default(),
            dragged_ms: None,
        }
    }

    /// The directory whose images the gallery shows: the slideshow directory.
    fn gallery_dir(&self) -> Option<PathBuf> {
        let config_dir = self.doc.path().parent()?;
        jantar_config::slideshow_dir(&self.config.wallpaper.slideshow.dir, config_dir)
    }

    /// (Re)load the thumbnails when the directory changed.
    fn load_gallery(&mut self) -> Task<Message> {
        let dir = self.gallery_dir();
        if self.gallery.generation != 0 && dir == self.gallery.dir {
            return Task::none();
        }
        let files: Vec<PathBuf> = dir
            .as_deref()
            .map(jantar_config::wallpaper_files)
            .unwrap_or_default()
            .into_iter()
            .take(GALLERY_MAX)
            .collect();
        self.gallery.generation += 1;
        self.gallery.dir = dir;
        self.gallery.items = files.into_iter().map(|p| (p, Thumb::Loading)).collect();
        self.gallery.next = 0;
        Task::batch((0..THUMBS_IN_FLIGHT).map(|_| self.next_thumb()))
    }

    /// Start decoding the next thumbnail, if any is left.
    fn next_thumb(&mut self) -> Task<Message> {
        let i = self.gallery.next;
        let Some((path, _)) = self.gallery.items.get(i) else {
            return Task::none();
        };
        self.gallery.next += 1;
        let (path, generation) = (path.clone(), self.gallery.generation);
        Task::perform(async move { thumbs::make(&path) }, move |r| {
            Message::Thumb(generation, i, r)
        })
    }

    pub fn title(&self) -> String {
        tr(self.lang, Msg::Title).to_string()
    }

    /// The window follows the desktop theme from `jantar.toml`.
    pub fn theme(&self) -> Theme {
        let t = &self.config.theme;
        Theme::custom(
            "Jantar",
            Palette {
                background: icolor(t.background),
                text: icolor(t.foreground),
                primary: icolor(t.accent),
                success: IColor::from_rgb8(0x7c, 0xb3, 0x6a),
                warning: IColor::from_rgb8(0xe8, 0xc0, 0x40),
                danger: IColor::from_rgb8(0xe0, 0x60, 0x50),
            },
        )
    }

    fn write(&mut self, edit: impl FnOnce(&mut ConfigDoc)) {
        match self.doc.change(edit) {
            Ok(config) => {
                self.config = config;
                self.status = Status::Saved;
            }
            Err(e) => self.status = Status::Error(e),
        }
    }

    /// Paths as written in jantar.toml are resolved like the shell does.
    fn resolve(&self, value: &str) -> Option<PathBuf> {
        let dir = self.doc.path().parent()?.to_path_buf();
        jantar_config::resolve_path(value, &dir)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let lang = self.lang;
        match message {
            Message::Page(page) => {
                self.page = page;
                if page == Page::Displays {
                    return self.displays.ensure_loaded().map(Message::Displays);
                }
                if page == Page::Clock {
                    return self.tick();
                }
                return Task::none();
            }
            Message::Displays(m) => {
                let task = self.displays.update(m, &self.config).map(Message::Displays);
                if let Some(layout) = self.displays.take_save() {
                    self.write(|d| d.set_layouts(&layout.profiles, &layout.loose));
                    if let Status::Error(e) = &self.status {
                        self.displays.save_failed(e.clone());
                    }
                }
                return task;
            }
            Message::Thumb(generation, i, result) => {
                if generation != self.gallery.generation {
                    return Task::none();
                }
                if let Some((path, thumb)) = self.gallery.items.get_mut(i) {
                    *thumb = match result {
                        Ok(rgba) => {
                            Thumb::Ready(image::Handle::from_rgba(rgba.width, rgba.height, rgba.pixels))
                        }
                        Err(e) => {
                            eprintln!("jantar-settings: thumbnail {}: {e}", path.display());
                            Thumb::Failed
                        }
                    };
                }
                return self.next_thumb();
            }
            Message::Browse(kind) => {
                let (title, folder) = match kind {
                    Kind::Image => (
                        Msg::ChooseImage,
                        self.resolve(&self.config.wallpaper.image)
                            .and_then(|p| p.parent().map(Path::to_path_buf))
                            .or_else(|| self.gallery.dir.clone()),
                    ),
                    Kind::Directory => (Msg::ChooseDir, self.gallery.dir.clone()),
                };
                let (title, filter) = (tr(lang, title).to_string(), tr(lang, Msg::Images).to_string());
                return Task::perform(portal::choose(kind, title, filter, folder), move |r| {
                    Message::Chosen(kind, r)
                });
            }
            Message::Chosen(_, Ok(None)) => return Task::none(),
            Message::Chosen(_, Err(e)) => {
                self.status = Status::Error(format!("{}: {e}", tr(lang, Msg::NoPortal)));
                return Task::none();
            }
            Message::Chosen(Kind::Directory, Ok(Some(dir))) => {
                return self.update(Message::Dir(jantar_config::portable_path(&dir)));
            }
            Message::Chosen(Kind::Image, Ok(Some(path))) => return self.update(Message::Pick(path)),
            Message::Pick(path) => {
                let value = jantar_config::portable_path(&path);
                self.image = value.clone();
                self.write(|d| {
                    d.set(&["wallpaper", "image"], value);
                    d.set(&["wallpaper", "mode"], "single");
                });
            }
            Message::Mode(m) => self.write(|d| d.set(&["wallpaper", "mode"], m.as_str())),
            Message::Fit(c) => self.write(|d| d.set(&["wallpaper", "fit"], c.value.as_str())),
            Message::Swatch(c) => {
                self.color = c.to_string();
                self.write(|d| d.set(&["wallpaper", "color"], c.to_string()));
            }
            Message::Panel(m) => {
                if let Some(w) = self.panel.update(m, &self.config) {
                    self.write(|d| match w {
                        panel_page::Write::Str(k, v) => d.set(k, v),
                        panel_page::Write::Int(k, v) => d.set(k, v),
                        panel_page::Write::Float(k, v) => d.set(k, v),
                        panel_page::Write::Bool(k, v) => d.set(k, v),
                        panel_page::Write::List(k, v) => d.set_strings(k, &v),
                    });
                }
            }
            Message::ClockTick => {
                self.ticking = false;
                if self.page == Page::Clock {
                    return self.tick();
                }
            }
            Message::ClockPreset(i) => {
                if let Some((format, _)) = CLOCK_PRESETS.get(i) {
                    return self.update(Message::ClockText((*format).to_string()));
                }
            }
            Message::ClockText(s) => {
                self.clock = s.clone();
                match jantar_config::TimeFormat::try_from(s.trim().to_string()) {
                    Ok(f) => {
                        let f = f.as_str().to_string();
                        self.write(|d| d.set(&["panel", "widget", "clock", "format"], f));
                    }
                    Err(_) => {
                        self.status = Status::Field(Field::Clock, tr(lang, Msg::BadClock).into());
                    }
                }
            }
            Message::ColorText(s) => {
                self.color = s.clone();
                match Color::try_from(s.trim().to_string()) {
                    Ok(c) => self.write(|d| d.set(&["wallpaper", "color"], c.to_string())),
                    Err(_) => {
                        self.status = Status::Field(Field::Color, tr(lang, Msg::BadColor).into());
                    }
                }
            }
            Message::Image(s) => {
                self.image = s.clone();
                let value = s.trim().to_string();
                match self.resolve(&value) {
                    _ if value.is_empty() => self.write(|d| d.set(&["wallpaper", "image"], "")),
                    Some(p) if p.is_file() => self.write(|d| d.set(&["wallpaper", "image"], value)),
                    _ => self.status = Status::Field(Field::Image, tr(lang, Msg::NoFile).into()),
                }
            }
            Message::Dir(s) => {
                self.dir = s.clone();
                let value = s.trim().to_string();
                match self.resolve(&value) {
                    _ if value.is_empty() => self.write(|d| d.set(&["wallpaper", "slideshow", "dir"], "")),
                    Some(p) if p.is_dir() => self.write(|d| d.set(&["wallpaper", "slideshow", "dir"], value)),
                    _ => self.status = Status::Field(Field::Dir, tr(lang, Msg::NoDir).into()),
                }
                return self.load_gallery();
            }
            Message::Interval(s) => {
                self.interval = s.clone();
                match jantar_config::Interval::try_from(s.trim().to_string()) {
                    Ok(i) => {
                        let v = i.to_string();
                        self.write(|d| d.set(&["wallpaper", "slideshow", "interval"], v));
                    }
                    Err(_) => {
                        self.status = Status::Field(Field::Interval, tr(lang, Msg::BadInterval).into());
                    }
                }
            }
            Message::Transition(c) => {
                self.write(|d| d.set(&["wallpaper", "slideshow", "transition"], c.value.as_str()));
            }
            Message::TransitionMs(ms) => self.dragged_ms = Some(ms),
            Message::TransitionMsReleased => {
                if let Some(ms) = self.dragged_ms.take() {
                    self.write(|d| d.set(&["wallpaper", "slideshow", "transition_ms"], i64::from(ms)));
                }
            }
            Message::Shuffle(b) => self.write(|d| d.set(&["wallpaper", "slideshow", "shuffle"], b)),
        }
        Task::none()
    }

    /// Thumbnails; in single mode they are buttons and the current image is outlined.
    fn gallery(&self) -> Element<'_, Message> {
        let w = &self.config.wallpaper;
        let pickable = w.mode == WallpaperMode::Single;
        let current = self.resolve(&w.image);
        if self.gallery.items.is_empty() {
            let dir = self
                .gallery
                .dir
                .as_deref()
                .map(|d| d.display().to_string())
                .unwrap_or_default();
            return text(format!("{} {dir}", tr(self.lang, Msg::NoImages)))
                .style(text::secondary)
                .into();
        }
        let tiles = self.gallery.items.iter().map(|(path, thumb)| {
            let content: Element<'_, Message> = match thumb {
                Thumb::Ready(handle) => image(handle.clone())
                    .width(thumbs::WIDTH)
                    .height(thumbs::HEIGHT)
                    .into(),
                Thumb::Loading | Thumb::Failed => space().width(thumbs::WIDTH).height(thumbs::HEIGHT).into(),
            };
            let selected = pickable && current.as_deref() == Some(path.as_path());
            button(content)
                .padding(3)
                .on_press_maybe(pickable.then(|| Message::Pick(path.clone())))
                .style(move |theme: &Theme, status| {
                    let accent = theme.palette().primary;
                    let border = match status {
                        _ if selected => accent,
                        button::Status::Hovered => accent.scale_alpha(0.6),
                        _ => IColor::from_rgba8(255, 255, 255, 0.12),
                    };
                    button::Style {
                        background: Some(Background::Color(IColor::from_rgba8(0, 0, 0, 0.25))),
                        border: Border {
                            color: border,
                            width: if selected { 2.0 } else { 1.0 },
                            radius: 4.0.into(),
                        },
                        ..button::Style::default()
                    }
                })
                .into()
        });
        row(tiles).spacing(8).wrap().into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let t = |m| tr(self.lang, m);
        let entry = |page: Page, label: Msg| {
            let current = self.page == page;
            button(text(t(label)))
                .width(Length::Fill)
                .on_press_maybe((!current).then_some(Message::Page(page)))
                .style(move |theme: &Theme, status| {
                    let p = theme.palette();
                    button::Style {
                        background: match status {
                            _ if current => Some(Background::Color(p.primary.scale_alpha(0.25))),
                            button::Status::Hovered => Some(Background::Color(p.primary.scale_alpha(0.12))),
                            _ => None,
                        },
                        text_color: p.text,
                        border: Border {
                            radius: 4.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }
                })
        };
        let sidebar = column![
            entry(Page::Wallpaper, Msg::Wallpaper),
            entry(Page::Displays, Msg::Displays),
            entry(Page::Panel, Msg::Panel),
            entry(Page::Clock, Msg::Clock),
        ]
        .spacing(4)
        .padding(12)
        .width(170);
        let content = match self.page {
            Page::Wallpaper => self.wallpaper_page(),
            Page::Clock => self.clock_page(),
            Page::Panel => {
                let page = column![
                    self.panel.view(&self.config, self.lang).map(Message::Panel),
                    self.status_line(),
                    text(self.doc.path().display().to_string())
                        .size(12)
                        .style(text::secondary),
                ]
                .spacing(16)
                .padding(24)
                .max_width(640);
                container(scrollable(page)).height(Length::Fill).into()
            }
            Page::Displays => container(scrollable(
                container(self.displays.view(self.lang).map(Message::Displays))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
        };
        row![sidebar, rule::vertical(1), content].into()
    }

    fn wallpaper_page(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let w = &self.config.wallpaper;

        let mode = row![
            radio(t(Msg::Single), WallpaperMode::Single, Some(w.mode), Message::Mode),
            radio(
                t(Msg::Slideshow),
                WallpaperMode::Slideshow,
                Some(w.mode),
                Message::Mode
            ),
        ]
        .spacing(24);

        let source: Element<'_, Message> = match w.mode {
            WallpaperMode::Single => self.field(
                t(Msg::ImageFile),
                row![
                    text_input(t(Msg::ImageHint), &self.image).on_input(Message::Image),
                    button(text(t(Msg::Choose))).on_press(Message::Browse(Kind::Image)),
                ]
                .spacing(8),
                Field::Image,
            ),
            WallpaperMode::Slideshow => {
                let transitions = [
                    Choice {
                        value: Transition::Crossfade,
                        label: t(Msg::Crossfade),
                    },
                    Choice {
                        value: Transition::None,
                        label: t(Msg::NoTransition),
                    },
                ];
                let current = transitions
                    .iter()
                    .copied()
                    .find(|c| c.value == w.slideshow.transition);
                let ms = self.dragged_ms.unwrap_or(w.slideshow.transition_ms.get());
                column![
                    self.field(
                        t(Msg::Directory),
                        row![
                            text_input(&self.dir_hint, &self.dir).on_input(Message::Dir),
                            button(text(t(Msg::Choose))).on_press(Message::Browse(Kind::Directory)),
                        ]
                        .spacing(8),
                        Field::Dir,
                    ),
                    self.field(
                        t(Msg::Interval),
                        text_input("10m", &self.interval)
                            .on_input(Message::Interval)
                            .width(120),
                        Field::Interval,
                    ),
                    labeled(
                        t(Msg::Transition),
                        pick_list(transitions, current, Message::Transition).into(),
                    ),
                    labeled(
                        t(Msg::TransitionTime),
                        row![
                            slider(0..=3000, ms.min(3000), |v| Message::TransitionMs(v / 50 * 50))
                                .on_release(Message::TransitionMsReleased)
                                .width(220),
                            text(format!("{ms} ms")),
                        ]
                        .spacing(12)
                        .align_y(iced::Center)
                        .into(),
                    ),
                    checkbox(w.slideshow.shuffle)
                        .label(t(Msg::Shuffle))
                        .on_toggle(Message::Shuffle),
                ]
                .spacing(14)
                .into()
            }
        };

        let fits = [
            Choice {
                value: Fit::Fill,
                label: t(Msg::FitFill),
            },
            Choice {
                value: Fit::Fit,
                label: t(Msg::FitFit),
            },
            Choice {
                value: Fit::Center,
                label: t(Msg::FitCenter),
            },
            Choice {
                value: Fit::Tile,
                label: t(Msg::FitTile),
            },
        ];
        let fit = fits.iter().copied().find(|c| c.value == w.fit);

        let swatches = SWATCHES.iter().fold(row![].spacing(6), |r, &c| {
            let selected = c == w.color;
            r.push(
                button(space().width(22).height(22))
                    .padding(0)
                    .on_press(Message::Swatch(c))
                    .style(move |theme: &Theme, _| button::Style {
                        background: Some(Background::Color(icolor(c))),
                        border: Border {
                            color: if selected {
                                theme.palette().primary
                            } else {
                                IColor::from_rgba8(255, 255, 255, 0.25)
                            },
                            width: if selected { 2.0 } else { 1.0 },
                            radius: 4.0.into(),
                        },
                        ..button::Style::default()
                    }),
            )
        });
        let color = column![
            swatches,
            self.field(
                "",
                text_input("#3a2c1e", &self.color)
                    .on_input(Message::ColorText)
                    .width(120),
                Field::Color,
            ),
        ]
        .spacing(8);

        let page = column![
            text(t(Msg::Wallpaper)).size(22),
            rule::horizontal(1),
            labeled(t(Msg::Mode), mode.into()),
            source,
            self.gallery(),
            labeled(t(Msg::Fit), pick_list(fits, fit, Message::Fit).into()),
            labeled(t(Msg::Color), color.into()),
            space().height(Length::Fill),
            self.status_line(),
            text(self.doc.path().display().to_string())
                .size(12)
                .style(text::secondary),
        ]
        .spacing(16)
        .padding(24)
        .max_width(640);

        container(scrollable(page)).height(Length::Fill).into()
    }

    /// A ClockTick at the next full second (one at a time; a pool thread sleeps meanwhile:
    /// iced's timers need an async runtime we do not build).
    fn tick(&mut self) -> Task<Message> {
        if self.ticking {
            return Task::none();
        }
        self.ticking = true;
        let ms = 1000 - u64::from(chrono::Local::now().timestamp_subsec_millis().min(999));
        Task::perform(
            async move { std::thread::sleep(std::time::Duration::from_millis(ms)) },
            |()| Message::ClockTick,
        )
    }

    /// Saved / the error of the last write.
    fn status_line(&self) -> Element<'_, Message> {
        match &self.status {
            Status::Saved => text(tr(self.lang, Msg::Saved)).style(text::success),
            Status::Error(e) => text(e.clone()).style(text::danger),
            Status::Idle | Status::Field(..) => text(""),
        }
        .into()
    }

    /// The panel clock's format: ready-made ones with what they show now, or a strftime
    /// format of one's own.
    fn clock_page(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let now = chrono::Local::now();
        let current = self.config.panel.widget.clock.format.as_str();
        let selected = CLOCK_PRESETS.iter().position(|(f, _)| *f == current);
        let presets =
            CLOCK_PRESETS
                .iter()
                .enumerate()
                .fold(column![].spacing(10), |col, (i, (format, label))| {
                    let shown = format!("{}   {}", t(*label), now.format(format));
                    col.push(radio(shown, i, selected, Message::ClockPreset))
                });
        let preview = match jantar_config::TimeFormat::try_from(self.clock.trim().to_string()) {
            Ok(f) => now.format(f.as_str()).to_string(),
            Err(_) => String::new(),
        };
        let own = column![
            self.field(
                "",
                text_input("%H:%M", &self.clock)
                    .on_input(Message::ClockText)
                    .width(220),
                Field::Clock,
            ),
            text(format!("{}: {preview}", t(Msg::Preview))).size(14),
            text(t(Msg::ClockHelp)).size(12).style(text::secondary),
        ]
        .spacing(8);
        let page = column![
            text(t(Msg::Clock)).size(22),
            rule::horizontal(1),
            labeled(t(Msg::ClockFormat), presets.into()),
            labeled(t(Msg::ClockOwn), own.into()),
            space().height(Length::Fill),
            self.status_line(),
            text(self.doc.path().display().to_string())
                .size(12)
                .style(text::secondary),
        ]
        .spacing(16)
        .padding(24)
        .max_width(640);
        container(scrollable(page)).height(Length::Fill).into()
    }

    /// A labeled input with its error line (only shown while that field is invalid).
    fn field<'a>(
        &self,
        label: &'a str,
        input: impl Into<Element<'a, Message>>,
        which: Field,
    ) -> Element<'a, Message> {
        let error = match &self.status {
            Status::Field(f, msg) if *f == which => Some(text(msg.clone()).size(13).style(text::danger)),
            _ => None,
        };
        let body = column![input.into()].push(error).spacing(4);
        if label.is_empty() {
            body.into()
        } else {
            labeled(label, body.into())
        }
    }
}

/// `$XDG_PICTURES_DIR/Tapety`, with the home directory shown as `~`.
fn default_slideshow_dir() -> String {
    let Some(dir) = jantar_config::pictures_dir().map(|d| d.join(jantar_config::SLIDESHOW_SUBDIR)) else {
        return jantar_config::SLIDESHOW_SUBDIR.into();
    };
    jantar_config::portable_path(&dir)
}

fn labeled<'a>(label: &'a str, content: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).width(170), content]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_reach_the_file_text() {
        let path = std::path::Path::new("/nonexistent/jantar.toml");
        let doc = ConfigDoc::from_text(path, "version = 1\n").expect("parses");
        let config = doc.config().expect("valid");
        let mut app = App::new(doc, config, Lang::En);
        // Writing fails (no such directory), so the change is rolled back.
        let _ = app.update(Message::Mode(WallpaperMode::Slideshow));
        assert!(matches!(app.status, Status::Error(_)));
        assert_eq!(app.config.wallpaper.mode, WallpaperMode::Single);
        // Invalid text is kept in the field and not written.
        let _ = app.update(Message::Interval("10 minutes".into()));
        assert_eq!(app.interval, "10 minutes");
        assert!(matches!(app.status, Status::Field(Field::Interval, _)));
    }

    #[test]
    fn clock_format_is_written_to_its_table() {
        let dir = std::env::temp_dir().join(format!("jantar-clock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("jantar.toml");
        let doc = ConfigDoc::from_text(&path, "version = 1\n").expect("parses");
        let config = doc.config().expect("valid");
        let mut app = App::new(doc, config, Lang::En);
        let _ = app.update(Message::ClockPreset(1));
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(app.config.panel.widget.clock.format.as_str(), "%H:%M:%S");
        assert!(written.contains("format = \"%H:%M:%S\""), "{written}");
        // An empty format is not written.
        let _ = app.update(Message::ClockText(" ".into()));
        assert!(matches!(app.status, Status::Field(Field::Clock, _)));
        assert_eq!(app.config.panel.widget.clock.format.as_str(), "%H:%M:%S");
    }
}
