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

use crate::doc::ConfigDoc;
use crate::portal::{self, Kind};
use crate::thumbs::{self, Rgba};
use crate::tr::{Msg, tr};

pub struct App {
    doc: ConfigDoc,
    config: Config,
    lang: Lang,
    /// Text fields as typed (may be invalid or not written yet).
    image: String,
    dir: String,
    interval: String,
    color: String,
    /// Placeholder of the directory field: the slideshow directory used when it is empty.
    dir_hint: String,
    status: Status,
    gallery: Gallery,
}

/// Thumbnails of the slideshow directory: pick a wallpaper by clicking it.
#[derive(Default)]
struct Gallery {
    dir: Option<PathBuf>,
    /// Bumped on every reload, so late results for an old directory are ignored.
    generation: u64,
    items: Vec<(PathBuf, Thumb)>,
}

enum Thumb {
    Loading,
    Ready(image::Handle),
    Failed,
}

/// At most this many thumbnails are decoded (a huge directory should not stall the window).
const GALLERY_MAX: usize = 120;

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
}

#[derive(Debug, Clone)]
pub enum Message {
    Mode(WallpaperMode),
    Fit(Choice<Fit>),
    Swatch(Color),
    ColorText(String),
    Image(String),
    Dir(String),
    Interval(String),
    Transition(Choice<Transition>),
    TransitionMs(u32),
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

pub fn hex(c: Color) -> String {
    if c.a == 255 {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
    }
}

/// An interval the way people write it: "10m" rather than "600s".
pub fn interval_text(secs: u64) -> String {
    match secs {
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn icolor(c: Color) -> IColor {
    IColor::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

impl App {
    /// The initial state and the task that loads the thumbnails.
    pub fn boot(doc: ConfigDoc, config: Config, lang: Lang) -> (Self, Task<Message>) {
        let mut app = Self::new(doc, config, lang);
        let task = app.load_gallery();
        (app, task)
    }

    pub fn new(doc: ConfigDoc, config: Config, lang: Lang) -> Self {
        let w = &config.wallpaper;
        Self {
            image: w.image.clone(),
            dir: w.slideshow.dir.clone(),
            interval: interval_text(w.slideshow.interval.0.as_secs()),
            color: hex(w.color),
            dir_hint: format!("{}{}", tr(lang, Msg::DirHint), default_slideshow_dir()),
            doc,
            config,
            lang,
            status: Status::Idle,
            gallery: Gallery::default(),
        }
    }

    /// The directory whose images the gallery shows: the slideshow directory.
    fn gallery_dir(&self) -> Option<PathBuf> {
        let config_dir = self.doc.path().parent()?;
        jantar_config::slideshow_dir(&self.config.wallpaper.slideshow.dir, config_dir)
    }

    /// (Re)load the thumbnails when the directory changed; one task per image.
    fn load_gallery(&mut self) -> Task<Message> {
        let dir = self.gallery_dir();
        if dir == self.gallery.dir && !self.gallery.items.is_empty() {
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
        self.gallery.items = files.iter().map(|p| (p.clone(), Thumb::Loading)).collect();
        let generation = self.gallery.generation;
        Task::batch(files.into_iter().enumerate().map(|(i, path)| {
            Task::perform(async move { thumbs::make(&path) }, move |r| {
                Message::Thumb(generation, i, r)
            })
        }))
    }

    /// How a path is written to jantar.toml: `~/...` under the home directory (the file
    /// stays portable between machines), otherwise as is.
    fn config_path_text(path: &Path) -> String {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => path.display().to_string(),
        }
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
            Message::Thumb(generation, i, result) => {
                if generation == self.gallery.generation
                    && let Some((path, thumb)) = self.gallery.items.get_mut(i)
                {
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
                return Task::none();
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
                return self.update(Message::Dir(Self::config_path_text(&dir)));
            }
            Message::Chosen(Kind::Image, Ok(Some(path))) => return self.update(Message::Pick(path)),
            Message::Pick(path) => {
                let value = Self::config_path_text(&path);
                self.image = value.clone();
                self.write(|d| {
                    d.set(&["wallpaper", "image"], value);
                    d.set(&["wallpaper", "mode"], "single");
                });
            }
            Message::Mode(m) => self.write(|d| d.set(&["wallpaper", "mode"], mode_str(m))),
            Message::Fit(c) => self.write(|d| d.set(&["wallpaper", "fit"], fit_str(c.value))),
            Message::Swatch(c) => {
                self.color = hex(c);
                self.write(|d| d.set(&["wallpaper", "color"], hex(c)));
            }
            Message::ColorText(s) => {
                self.color = s.clone();
                match Color::try_from(s.trim().to_string()) {
                    Ok(c) => self.write(|d| d.set(&["wallpaper", "color"], hex(c))),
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
                        let v = interval_text(i.0.as_secs());
                        self.write(|d| d.set(&["wallpaper", "slideshow", "interval"], v));
                    }
                    Err(_) => {
                        self.status = Status::Field(Field::Interval, tr(lang, Msg::BadInterval).into());
                    }
                }
            }
            Message::Transition(c) => {
                let v = match c.value {
                    Transition::Crossfade => "crossfade",
                    Transition::None => "none",
                };
                self.write(|d| d.set(&["wallpaper", "slideshow", "transition"], v));
            }
            Message::TransitionMs(ms) => {
                self.write(|d| d.set(&["wallpaper", "slideshow", "transition_ms"], i64::from(ms)));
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
                let ms = w.slideshow.transition_ms.get();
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
                            slider(0..=3000, ms.min(3000), |v| Message::TransitionMs(v / 50 * 50)).width(220),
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

        let status = match &self.status {
            Status::Saved => text(t(Msg::Saved)).style(text::success),
            Status::Error(e) => text(e.clone()).style(text::danger),
            Status::Idle | Status::Field(..) => text(""),
        };

        let page = column![
            text(t(Msg::Wallpaper)).size(22),
            rule::horizontal(1),
            labeled(t(Msg::Mode), mode.into()),
            source,
            self.gallery(),
            labeled(t(Msg::Fit), pick_list(fits, fit, Message::Fit).into()),
            labeled(t(Msg::Color), color.into()),
            space().height(Length::Fill),
            status,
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
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| dir.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

fn labeled<'a>(label: &'a str, content: Element<'a, Message>) -> Element<'a, Message> {
    row![text(label).width(170), content]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

fn mode_str(m: WallpaperMode) -> &'static str {
    match m {
        WallpaperMode::Single => "single",
        WallpaperMode::Slideshow => "slideshow",
    }
}

fn fit_str(f: Fit) -> &'static str {
    match f {
        Fit::Fill => "fill",
        Fit::Fit => "fit",
        Fit::Center => "center",
        Fit::Tile => "tile",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_interval_texts() {
        assert_eq!(hex(Color::rgb(0x3a, 0x2c, 0x1e)), "#3a2c1e");
        assert_eq!(
            hex(Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4
            }),
            "#01020304"
        );
        assert_eq!(interval_text(600), "10m");
        assert_eq!(interval_text(7200), "2h");
        assert_eq!(interval_text(90), "90s");
    }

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
}
