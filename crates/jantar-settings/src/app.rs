//! The settings window: state, messages and the "Wallpaper" page.
//!
//! Every change is written to `jantar.toml` at once (no "Apply"); the shell picks it up
//! through its file watcher. Text fields are written only when their value is usable
//! (an existing file or directory, a valid interval or color), so typing a path does
//! not flash the desktop through intermediate states.

use std::fmt;
use std::path::{Path, PathBuf};

use iced::widget::{
    button, checkbox, column, combo_box, container, image, pick_list, radio, row, rule, scrollable, slider,
    space, text, text_input,
};
use iced::{
    Background, Border, Color as IColor, Element, Length, Task, Theme,
    theme::{
        Palette,
        palette::{Extended, Pair},
    },
};
use jantar_config::{Color, Config, Fit, Lang, Scheme, Transition, WallpaperMode};

use crate::accent;
use crate::accessibility_page::{self, AccessibilityPage};
use crate::amber_page::{self, AmberPage};
use crate::autostart_page::{self, AutostartPage};
use crate::backup_page::{self, BackupPage};
use crate::cursor_page::{self, CursorPage};
use crate::datetime_page::{self, DateTime};
use crate::defaults_page::{self, DefaultsPage};
use crate::desktops_page::{self, DesktopsPage};
use crate::displays_page::{self, DisplaysPage};
use crate::gradient_page::{self, GradientEditor};
use crate::keyboard_page::{self, KeyboardPage};
use crate::keys_page::{self, KeysPage};
use crate::kiosk_page::{self, KioskPage};
use crate::mouse_page::{self, MousePage};
use crate::night_page::{self, NightPage};
use crate::notes_page::{self, NotesPage};
use crate::panel_page::{self, PanelPage, Write};
use crate::plugins_page::{self, PluginsPage};
use crate::power_page::{self, PowerPage};
use crate::sets_page::{self, SetsPage};
use crate::term_page::{self, TermPage};
use crate::thumbs::{self, Rgba};
use crate::tr::{Msg, tr};
use crate::windows_page::{self, WindowsPage};
use jantar_config::edit::ConfigDoc;
use jantar_xdg::portal;

/// Pages of the window, listed in the sidebar.
/// What a "Choose…" button asks the file dialog for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Wallpaper,
    Displays,
    NightLight,
    Kiosk,
    Backup,
    Printers,
    Sets,
    Accessibility,
    Notifications,
    Panel,
    Desktops,
    Clock,
    Appearance,
    Terminal,
    Keyboard,
    Mouse,
    Keys,
    Power,
    DefaultApps,
    Autostart,
    Amber,
    Plugins,
    About,
}

/// Accent swatches on the appearance page.
const ACCENTS: [Color; 8] = [
    Color::rgb(0xe8, 0xa0, 0x30),
    Color::rgb(0xe0, 0x60, 0x50),
    Color::rgb(0xd0, 0x5c, 0x9a),
    Color::rgb(0x8e, 0x6c, 0xd8),
    Color::rgb(0x1f, 0x6f, 0xc4),
    Color::rgb(0x2a, 0xa1, 0x98),
    Color::rgb(0x5c, 0xa8, 0x3c),
    Color::rgb(0xff, 0xd8, 0x00),
];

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
    term: TermPage,
    windows: WindowsPage,
    cursor: CursorPage,
    amber: AmberPage,
    power: PowerPage,
    night: NightPage,
    kiosk: KioskPage,
    backup: BackupPage,
    sets_page: SetsPage,
    /// This system can have the sets of programs.
    sets_here: bool,
    access: AccessibilityPage,
    notes: NotesPage,
    desktops: DesktopsPage,
    keyboard: KeyboardPage,
    mouse: MousePage,
    keys: KeysPage,
    gradient: GradientEditor,
    autostart: AutostartPage,
    defaults: DefaultsPage,
    time: DateTime,
    zones: combo_box::State<String>,
    plugins: PluginsPage,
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
    /// The accent field as typed.
    accent: String,
    /// Number of the last accent change: a slow "From the wallpaper" answer is dropped when
    /// the user chose something else meanwhile.
    accent_request: u64,
    /// Placeholder of the directory field.
    dir_hint: String,
    /// Installed wallpaper sets (read when the window opens).
    sets: Vec<jantar_config::WallpaperSet>,
    /// Images in each of `sets`, counted once.
    set_counts: Vec<usize>,
    /// The slideshow's source for the settings it was worked out for: (dir, set) →
    /// (directory shown, name of the automatic choice). Views ask on every redraw.
    sources: std::cell::RefCell<Option<(SourceKey, Sources)>>,
    /// "Own folder" picked while no directory is set yet: the directory field shows.
    own_folder: bool,
    status: Status,
    /// Writes so far, to clear only the latest "Saved".
    saves: u64,
    /// A timer for "Saved" is running.
    saved_timer: bool,
    gallery: Gallery,
    /// Transition time while the slider is dragged; written when it is released.
    dragged_ms: Option<u32>,
    /// The monitor whose own wallpaper the page edits; None = all monitors.
    monitor: Option<String>,
    /// The wallpaper the page edits: the chosen monitor's own (its missing values from
    /// the common one), else the common one.
    wall: jantar_config::Wallpaper,
    /// Connected monitors: connector name and description.
    monitors: Vec<(String, String)>,
    monitors_asked: bool,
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

/// The slideshow's `dir` and `set`.
type SourceKey = (String, String);
/// The gallery's directory and the name of the automatic choice.
type Sources = (Option<PathBuf>, String);

/// How long "Saved" stays under the page after a change.
const SAVED_FOR: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq)]
enum Status {
    Idle,
    /// Shown for `SAVED_FOR`, then cleared; the number tells the saves apart.
    Saved(u64),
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
    Accent,
}

#[derive(Debug, Clone)]
pub enum Message {
    Page(Page),
    About(crate::about_page::Message),
    Printers(crate::printers_page::Message),
    Displays(displays_page::Message),
    Panel(panel_page::Message),
    Term(term_page::Message),
    Windows(windows_page::Message),
    Cursor(cursor_page::Message),
    Amber(amber_page::Message),
    /// The "Saved" message of this save has been shown long enough.
    SavedShown(u64),
    Power(power_page::Message),
    Night(night_page::Message),
    Kiosk(kiosk_page::Message),
    Backup(backup_page::Message),
    Sets(sets_page::Message),
    Access(accessibility_page::Message),
    Notes(notes_page::Message),
    Desktops(desktops_page::Message),
    Keys(keys_page::Message),
    Keyboard(keyboard_page::Message),
    Mouse(mouse_page::Message),
    Gradient(gradient_page::Message),
    Autostart(autostart_page::Message),
    Defaults(defaults_page::Message),
    Time(datetime_page::Message),
    Plugins(plugins_page::Message),
    /// One of `CLOCK_PRESETS`.
    ClockPreset(usize),
    ClockText(String),
    /// A second passed (only while the clock page is shown: its previews follow).
    ClockTick,
    Scheme(Scheme),
    /// Qt programs in the scheme's colours.
    QtColors(bool),
    Accent(Color),
    AccentText(String),
    /// "From the wallpaper": the accent found in the wallpaper's thumbnail.
    AccentFromWallpaper,
    /// The accent found in the wallpaper, for request number `.0`.
    AccentFound(u64, Result<Option<Color>, String>),
    Mode(WallpaperMode),
    Fit(Choice<Fit>),
    Swatch(Color),
    ColorText(String),
    Image(String),
    Dir(String),
    /// The wallpaper set (or own folder) picked in the list.
    Set(SetChoice),
    Interval(String),
    Transition(Choice<Transition>),
    TransitionMs(u32),
    TransitionMsReleased,
    Shuffle(bool),
    /// A thumbnail was clicked: use that image as the single wallpaper.
    Pick(PathBuf),
    /// The connected monitors (connector name, description).
    Monitors(Result<Vec<(String, String)>, String>),
    /// The monitor picked above the wallpaper settings.
    Monitor(MonitorChoice),
    /// "Same as the other monitors": drop the monitor's own picture.
    MonitorReset,
    Thumb(u64, usize, Result<Rgba, String>),
    /// "Choose…": open the portal's file dialog.
    Browse(Kind),
    Chosen(Kind, Result<Option<PathBuf>, String>),
}

/// A monitor in the wallpaper page's list; `name` None = all monitors.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorChoice {
    name: Option<String>,
    label: String,
}

impl fmt::Display for MonitorChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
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

/// Where the slideshow's images come from, as offered in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetChoice {
    /// `set` and `dir` empty; the label names what that resolves to.
    Auto(String),
    Set {
        id: String,
        name: String,
        count: usize,
    },
    Folder(&'static str),
}

impl fmt::Display for SetChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetChoice::Auto(label) => f.write_str(label),
            SetChoice::Folder(label) => f.write_str(label),
            SetChoice::Set { name, count, .. } => write!(f, "{name} ({count})"),
        }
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
    /// `monitor`: open the wallpaper page on that monitor's own picture.
    pub fn boot(
        doc: ConfigDoc,
        config: Config,
        lang: Lang,
        page: Page,
        monitor: Option<String>,
    ) -> (Self, Task<Message>) {
        let mut app = Self::new(doc, config, lang);
        app.monitor = monitor;
        app.show_wall();
        let gallery = app.load_gallery();
        let page = app.update(Message::Page(page));
        (app, Task::batch([gallery, page]))
    }

    pub fn new(doc: ConfigDoc, config: Config, lang: Lang) -> Self {
        let w = config.wallpaper.clone();
        let sets = jantar_config::wallpaper_sets();
        let set_counts = sets
            .iter()
            .map(|s| jantar_config::wallpaper_files(&s.dir).len())
            .collect();
        Self {
            page: Page::Wallpaper,
            displays: DisplaysPage::default(),
            panel: PanelPage::default(),
            term: TermPage::default(),
            windows: WindowsPage::default(),
            cursor: CursorPage::default(),
            amber: AmberPage::default(),
            power: PowerPage::default(),
            night: NightPage::default(),
            kiosk: KioskPage::default(),
            backup: BackupPage::default(),
            sets_page: SetsPage::default(),
            sets_here: sets_page::supported(),
            access: AccessibilityPage::default(),
            notes: NotesPage::default(),
            desktops: DesktopsPage::default(),
            keyboard: KeyboardPage::default(),
            mouse: MousePage::default(),
            keys: KeysPage::default(),
            gradient: GradientEditor::new(&config.wallpaper.gradient),
            autostart: AutostartPage::default(),
            defaults: DefaultsPage::default(),
            time: DateTime::default(),
            zones: combo_box::State::new(Vec::new()),
            plugins: PluginsPage::default(),
            image: w.image.clone(),
            clock: config.panel.widget.clock.format.as_str().to_string(),
            ticking: false,
            dir: w.slideshow.dir.clone(),
            interval: w.slideshow.interval.to_string(),
            color: w.color.to_string(),
            accent: config.theme.accent.to_string(),
            accent_request: 0,
            dir_hint: default_slideshow_dir(),
            set_counts,
            sources: Default::default(),
            sets,
            // A folder from the file keeps its field while it is cleared and retyped.
            own_folder: !w.slideshow.dir.is_empty(),
            doc,
            config,
            lang,
            status: Status::Idle,
            saves: 0,
            saved_timer: false,
            gallery: Gallery::default(),
            dragged_ms: None,
            monitor: None,
            wall: w,
            monitors: Vec::new(),
            monitors_asked: false,
        }
    }

    /// The directory whose images the gallery shows: the slideshow directory.
    fn gallery_dir(&self) -> Option<PathBuf> {
        self.sources().0
    }

    /// The gallery's directory and the name of the automatic choice, worked out again
    /// only when the slideshow's `dir` or `set` changed.
    fn sources(&self) -> (Option<PathBuf>, String) {
        let s = &self.wall.slideshow;
        let key = (s.dir.clone(), s.set.clone());
        if let Some((k, v)) = self.sources.borrow().as_ref()
            && *k == key
        {
            return v.clone();
        }
        let config_dir = self.doc.path().parent();
        let source = |cfg: &jantar_config::Slideshow| {
            config_dir.and_then(|c| jantar_config::slideshow_source_among(cfg, c, &self.sets))
        };
        let shown = source(s).map(|src| src.dir().to_path_buf());
        let auto = jantar_config::Slideshow {
            dir: String::new(),
            set: String::new(),
            ..s.clone()
        };
        let auto_name = source(&auto)
            .map(|src| match src {
                jantar_config::SlideshowSource::Set(set) => set.name(self.lang).to_string(),
                jantar_config::SlideshowSource::Dir(d) => jantar_config::portable_path(&d),
            })
            .unwrap_or_default();
        let value = (shown, auto_name);
        *self.sources.borrow_mut() = Some((key, value.clone()));
        value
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

    /// The keyboard, while a shortcut waits for its new keys.
    pub fn subscription(&self) -> iced::Subscription<Message> {
        if self.page != Page::Keys || !self.keys.recording() {
            return iced::Subscription::none();
        }
        iced::keyboard::listen().filter_map(|event| match event {
            iced::keyboard::Event::KeyPressed { key, modifiers, .. } => {
                Some(Message::Keys(keys_page::Message::Pressed(key, modifiers)))
            }
            _ => None,
        })
    }

    pub fn title(&self) -> String {
        tr(self.lang, Msg::Title).to_string()
    }

    /// The window follows the desktop theme from `jantar.toml`.
    pub fn theme(&self) -> Theme {
        let t = &self.config.theme;
        let contrast = t.scheme == Scheme::Contrast;
        Theme::custom_with_fn(
            "Jantar",
            Palette {
                background: icolor(t.background),
                text: icolor(t.foreground),
                primary: icolor(t.accent),
                success: IColor::from_rgb8(0x7c, 0xb3, 0x6a),
                warning: IColor::from_rgb8(0xe8, 0xc0, 0x40),
                danger: IColor::from_rgb8(0xe0, 0x60, 0x50),
            },
            move |palette| {
                let mut all = Extended::generate(palette);
                if contrast {
                    // Outlines of fields, lines and scrollers, and the help texts: made
                    // from the background they are all but black on black.
                    let line = Pair::new(IColor::from_rgb8(0xa8, 0xa8, 0xa8), palette.background);
                    all.background.strong = line;
                    all.background.stronger = line;
                    all.background.strongest = line;
                    all.secondary.base = Pair::new(IColor::from_rgb8(0xe0, 0xe0, 0xe0), palette.background);
                }
                all
            },
        )
    }

    /// Another `jantar.toml` is in place: every page starts from it, only this one stays.
    fn start_again(&mut self, config: Config) -> Task<Message> {
        let doc = match ConfigDoc::load(self.doc.path()) {
            Ok(d) => d,
            Err(e) => {
                self.status = Status::Error(e);
                return Task::none();
            }
        };
        let (mut app, task) = Self::boot(doc, config, self.lang, self.page, None);
        app.backup = std::mem::take(&mut self.backup);
        app.sets_page = std::mem::take(&mut self.sets_page);
        app.saves = self.saves;
        *self = app;
        task
    }

    fn write(&mut self, edit: impl FnOnce(&mut ConfigDoc)) {
        match self.doc.change(edit) {
            Ok(config) => {
                self.config = config;
                self.wall = self.edited_wall();
                self.saves += 1;
                self.status = Status::Saved(self.saves);
            }
            Err(e) => self.status = Status::Error(e),
        }
    }

    /// The single wallpaper image on screen, if that is what the wallpaper shows (a
    /// slideshow's current picture is not known here; a plain color has none).
    fn wallpaper_image(&self) -> Option<PathBuf> {
        let w = &self.config.wallpaper;
        if w.mode != WallpaperMode::Single || w.image.trim().is_empty() {
            return None;
        }
        // No disk access: this is called on every redraw of the Appearance page.
        self.resolve(&w.image)
    }

    /// Paths as written in jantar.toml are resolved like the shell does.
    fn resolve(&self, value: &str) -> Option<PathBuf> {
        let dir = self.doc.path().parent()?.to_path_buf();
        jantar_config::resolve_path(value, &dir)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let saves = self.saves;
        let task = self.handle(message);
        if self.saves == saves || self.saved_timer {
            return task;
        }
        // A new save and no timer yet: "Saved" goes away after a while. One timer at a time
        // (a pool thread sleeps, as `tick`); typing saves on every key.
        Task::batch([task, self.saved_timer()])
    }

    fn saved_timer(&mut self) -> Task<Message> {
        self.saved_timer = true;
        let n = self.saves;
        Task::perform(async { std::thread::sleep(SAVED_FOR) }, move |()| {
            Message::SavedShown(n)
        })
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        let lang = self.lang;
        match message {
            Message::SavedShown(n) => {
                self.saved_timer = false;
                match self.status {
                    Status::Saved(now) if now == n => self.status = Status::Idle,
                    // Saved again meanwhile: shown for the full time after the last save.
                    Status::Saved(_) => return self.saved_timer(),
                    _ => {}
                }
                return Task::none();
            }
            Message::About(m) => crate::about_page::update(m),
            Message::Printers(m) => return crate::printers_page::update(m).map(Message::Printers),
            Message::Page(page) => {
                self.page = page;
                // "Saved" belongs to the page it was made on.
                if matches!(self.status, Status::Saved(_)) {
                    self.status = Status::Idle;
                }
                if page == Page::Displays {
                    return self.displays.ensure_loaded().map(Message::Displays);
                }
                if page == Page::Wallpaper && !self.monitors_asked {
                    self.monitors_asked = true;
                    // A short-lived connection of our own, like the displays page's.
                    return Task::perform(
                        async {
                            jantar_displays::Displays::connect()
                                .map(|d| {
                                    d.list()
                                        .into_iter()
                                        .filter(|d| d.enabled)
                                        .map(|d| {
                                            // Make and model: the description also holds the
                                            // serial and the connector, too long for the list.
                                            let short = [d.make.as_str(), d.model.as_str()]
                                                .iter()
                                                .filter(|s| !s.trim().is_empty())
                                                .copied()
                                                .collect::<Vec<_>>()
                                                .join(" ");
                                            let label = if short.is_empty() { d.description } else { short };
                                            (d.name, label)
                                        })
                                        .collect()
                                })
                                .map_err(|e| e.to_string())
                        },
                        Message::Monitors,
                    );
                }
                if page == Page::Sets {
                    return self
                        .sets_page
                        .load(lang, self.config.theme.accent)
                        .map(Message::Sets);
                }
                if page == Page::Kiosk {
                    self.kiosk.load();
                }
                if page == Page::Accessibility {
                    self.access.look_for_programs();
                }
                if page == Page::Clock {
                    let time = self.time.ensure_loaded().map(Message::Time);
                    return Task::batch([self.tick(), time]);
                }
                if page == Page::DefaultApps {
                    return self.defaults.ensure_loaded().map(Message::Defaults);
                }
                if page == Page::Autostart {
                    return self.autostart.ensure_loaded().map(Message::Autostart);
                }
                if page == Page::Plugins {
                    return self.plugins.ensure_loaded().map(Message::Plugins);
                }
                if page == Page::Power {
                    self.power.load_plugins(self.lang);
                }
                if page == Page::Amber {
                    self.amber.load_plugins(self.lang);
                }
                if page == Page::Keys {
                    self.keys.load(&self.config, self.lang);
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
                        self.resolve(self.shown_image())
                            .and_then(|p| p.parent().map(Path::to_path_buf))
                            .or_else(|| self.gallery.dir.clone()),
                    ),
                    Kind::Directory => (Msg::ChooseDir, self.gallery.dir.clone()),
                };
                let what = match kind {
                    Kind::Image => portal::Kind::Files {
                        name: tr(lang, Msg::Images).to_string(),
                        extensions: &jantar_config::IMAGE_EXTENSIONS,
                    },
                    Kind::Directory => portal::Kind::Directory,
                };
                let title = tr(lang, title).to_string();
                return Task::perform(portal::choose(what, title, folder), move |r| {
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
            Message::Monitors(Ok(list)) => self.monitors = list,
            Message::Monitors(Err(e)) => eprintln!("jantar-settings: monitors: {e}"),
            Message::Monitor(choice) => {
                self.monitor = choice.name;
                self.show_wall();
                return self.load_gallery();
            }
            Message::MonitorReset => {
                if let Some(name) = self.monitor.clone() {
                    self.write(|d| d.remove(&["wallpaper", "monitors", &name]));
                    self.show_wall();
                    return self.load_gallery();
                }
            }
            Message::Pick(path) => {
                let value = jantar_config::portable_path(&path);
                self.image = value.clone();
                self.write_wall(Write::Strs(vec![(IMAGE, value), (MODE, "single".into())]));
            }
            Message::Mode(m) => {
                self.write_wall(Write::Str(MODE, m.as_str().into()));
                if self.monitor.is_some() {
                    self.show_wall();
                    return self.load_gallery();
                }
            }
            Message::Fit(c) => self.write_wall(Write::Str(&["wallpaper", "fit"], c.value.as_str().into())),
            Message::Swatch(c) => {
                self.color = c.to_string();
                self.write_wall(Write::Str(COLOR, c.to_string()));
            }
            Message::Term(m) => {
                if let Some(w) = self.term.update(m, &self.config, lang) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Amber(amber_page::Message::Defaults) => {
                return self.update(Message::Page(Page::DefaultApps));
            }
            Message::Amber(m) => {
                if let Some(w) = self.amber.update(m, &self.config) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Windows(m) => {
                if let Some(w) = self.windows.update(m, &self.config) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Cursor(m) => {
                if let Some(w) = self.cursor.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Autostart(m) => self.autostart.update(m),
            Message::Defaults(m) => self.defaults.update(m),
            Message::Time(m) => {
                let fresh = matches!(&m, datetime_page::Message::Loaded(Ok(s))
                    if self.time.state.as_ref().and_then(|r| r.as_ref().ok()).is_none_or(|o| o.zones != s.zones));
                if let (true, datetime_page::Message::Loaded(Ok(s))) = (fresh, &m) {
                    self.zones = combo_box::State::new(s.zones.clone());
                }
                return self.time.update(m).map(Message::Time);
            }
            Message::Plugins(m) => {
                let (task, edit) = self.plugins.update(m, &self.config);
                if let Some(e) = edit {
                    self.write(|d| e.apply(d));
                }
                return task.map(Message::Plugins);
            }
            Message::Power(m) => {
                if let Some(w) = self.power.update(m, &self.config) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Night(m) => {
                if let Some(w) = self.night.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Access(m) => {
                if let Some(w) = self.access.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Kiosk(m) => {
                match self.kiosk.update(m, &self.config) {
                    Some(w) => self.write(|d| w.apply(d)),
                    // No "Saved" beside a question that is not answered yet.
                    None => self.status = Status::Idle,
                }
            }
            Message::Sets(m) => {
                return self
                    .sets_page
                    .update(m, lang, self.config.theme.accent)
                    .map(Message::Sets);
            }
            Message::Backup(m) => {
                let (task, restored) = self.backup.update(m, lang);
                let task = task.map(Message::Backup);
                if let Some(config) = restored {
                    return Task::batch([task, self.start_again(config)]);
                }
                return task;
            }
            Message::Notes(m) => {
                if let Some(w) = self.notes.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Keys(m) => {
                if let Some(e) = self.keys.update(m, &self.config) {
                    self.write(|d| e.apply(d));
                }
            }
            Message::Desktops(m) => {
                if let Some(w) = self.desktops.update(m, &self.config) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Keyboard(m) => {
                if let Some(w) = self.keyboard.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Mouse(m) => {
                if let Some(w) = self.mouse.update(m) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::Gradient(m) => {
                if let Some(w) = self.gradient.update(m, &self.wall.gradient) {
                    self.write_wall(w);
                }
            }
            Message::Panel(m) => {
                if let Some(w) = self.panel.update(m, &self.config) {
                    self.write(|d| w.apply(d));
                }
            }
            Message::QtColors(on) => self.write(|d| d.set(&["theme", "qt"], on)),
            Message::Scheme(scheme) => {
                self.accent_request += 1;
                self.accent = scheme.colors()[0].to_string();
                self.write(|d| {
                    d.set(&["theme", "scheme"], scheme.name());
                    // It would hide the scheme just chosen.
                    d.remove(&["accessibility", "high_contrast"]);
                    // The scheme's own colors.
                    for key in ["accent", "background", "foreground"] {
                        d.remove(&["theme", key]);
                    }
                });
                // The shell tells GTK and Qt (gsettings) when it reloads the file.
            }
            Message::Accent(c) => {
                self.accent_request += 1;
                self.accent = c.to_string();
                self.write(|d| d.set(&["theme", "accent"], c.to_string()));
            }
            Message::AccentText(s) => {
                self.accent_request += 1;
                self.accent = s.clone();
                match Color::try_from(s.trim().to_string()) {
                    Ok(c) => self.write(|d| d.set(&["theme", "accent"], c.to_string())),
                    Err(_) => {
                        self.status = Status::Field(Field::Accent, tr(lang, Msg::BadColor).into());
                    }
                }
            }
            Message::AccentFromWallpaper => {
                // A missing file fails in `thumbs::make`, and the error shows on the page.
                let Some(path) = self.wallpaper_image() else {
                    return Task::none();
                };
                self.accent_request += 1;
                let request = self.accent_request;
                return Task::perform(
                    async move {
                        thumbs::make(&path)
                            .map(|t| accent::from_pixels(&t.pixels))
                            .map_err(|e| format!("{}: {e}", path.display()))
                    },
                    move |r| Message::AccentFound(request, r),
                );
            }
            Message::AccentFound(request, _) if request != self.accent_request => {}
            Message::AccentFound(_, Ok(Some(c))) => return self.update(Message::Accent(c)),
            Message::AccentFound(_, Ok(None)) => {
                self.status = Status::Field(Field::Accent, tr(lang, Msg::NoAccent).into());
            }
            Message::AccentFound(_, Err(e)) => self.status = Status::Error(e),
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
                    Ok(c) => self.write_wall(Write::Str(COLOR, c.to_string())),
                    Err(_) => {
                        self.status = Status::Field(Field::Color, tr(lang, Msg::BadColor).into());
                    }
                }
            }
            Message::Image(s) => {
                self.image = s.clone();
                let value = s.trim().to_string();
                match self.resolve(&value) {
                    _ if value.is_empty() => self.write_wall(Write::Str(IMAGE, value)),
                    Some(p) if p.is_file() => self.write_wall(Write::Str(IMAGE, value)),
                    _ => self.status = Status::Field(Field::Image, tr(lang, Msg::NoFile).into()),
                }
            }
            Message::Dir(s) => {
                self.dir = s.clone();
                let value = s.trim().to_string();
                match self.resolve(&value) {
                    _ if value.is_empty() => self.write_wall(Write::Str(DIR, value)),
                    Some(p) if p.is_dir() => self.write_wall(Write::Str(DIR, value)),
                    _ => self.status = Status::Field(Field::Dir, tr(lang, Msg::NoDir).into()),
                }
                return self.load_gallery();
            }
            Message::Set(choice) => {
                self.own_folder = matches!(choice, SetChoice::Folder(_));
                let set = match choice {
                    SetChoice::Set { id, .. } => id,
                    SetChoice::Auto(_) | SetChoice::Folder(_) => String::new(),
                };
                if !self.own_folder {
                    self.dir.clear();
                    self.write_wall(Write::Strs(vec![(DIR, String::new()), (SET, set)]));
                }
                return self.load_gallery();
            }
            Message::Interval(s) => {
                self.interval = s.clone();
                match jantar_config::Interval::try_from(s.trim().to_string()) {
                    Ok(i) => {
                        let v = i.to_string();
                        self.write_wall(Write::Str(&["wallpaper", "slideshow", "interval"], v));
                    }
                    Err(_) => {
                        self.status = Status::Field(Field::Interval, tr(lang, Msg::BadInterval).into());
                    }
                }
            }
            Message::Transition(c) => {
                self.write_wall(Write::Str(
                    &["wallpaper", "slideshow", "transition"],
                    c.value.as_str().into(),
                ));
            }
            Message::TransitionMs(ms) => self.dragged_ms = Some(ms),
            Message::TransitionMsReleased => {
                if let Some(ms) = self.dragged_ms.take() {
                    self.write_wall(Write::Int(
                        &["wallpaper", "slideshow", "transition_ms"],
                        i64::from(ms),
                    ));
                }
            }
            Message::Shuffle(b) => self.write_wall(Write::Bool(&["wallpaper", "slideshow", "shuffle"], b)),
        }
        Task::none()
    }

    /// The picture the page edits: the chosen monitor's own, else the common one.
    fn shown_image(&self) -> &str {
        if self.following() { "" } else { &self.wall.image }
    }

    /// The wallpaper the page edits, worked out from the configuration.
    fn edited_wall(&self) -> jantar_config::Wallpaper {
        match &self.monitor {
            Some(name) => self.config.wallpaper.for_output(name).into_owned(),
            None => self.config.wallpaper.clone(),
        }
    }

    /// The chosen monitor shows the same wallpaper as the others.
    fn following(&self) -> bool {
        self.monitor
            .as_ref()
            .is_some_and(|name| self.config.wallpaper.own(name).is_none())
    }

    /// Fill the fields with the edited wallpaper (another monitor chosen, or its mode
    /// changed).
    fn show_wall(&mut self) {
        let w = self.edited_wall();
        self.image = w.image.clone();
        self.dir = w.slideshow.dir.clone();
        self.own_folder = !w.slideshow.dir.is_empty();
        self.interval = w.slideshow.interval.to_string();
        self.color = w.color.to_string();
        self.gradient = GradientEditor::new(&w.gradient);
        self.wall = w;
    }

    /// Write a wallpaper setting: to `[wallpaper]`, or with a monitor chosen to its
    /// `[wallpaper.monitors.<name>]`. A monitor's own slideshow or gradient starts as a
    /// copy of the common one, so changing one value keeps the others.
    fn write_wall(&mut self, w: Write) {
        let Some(name) = self.monitor.clone() else {
            self.write(|d| w.apply(d));
            return;
        };
        let common = self.config.wallpaper.clone();
        let own = common.monitors.get(&name).cloned().unwrap_or_default();
        self.write(|d| {
            let at = |k: &[&str]| under_monitor(&name, k);
            w.clone().apply_at(d, &at);
            // The mode now decides which table the monitor needs.
            let now = d
                .config()
                .ok()
                .and_then(|c| c.wallpaper.monitors.get(&name).cloned())
                .unwrap_or_default();
            let copy = match now.mode() {
                Some(WallpaperMode::Slideshow) if own.slideshow.is_none() => {
                    Some(slideshow_write(&common.slideshow))
                }
                Some(WallpaperMode::Gradient) if own.gradient.is_none() => {
                    Some(gradient_write(&common.gradient))
                }
                Some(WallpaperMode::Single) if now.image.trim().is_empty() && !common.image.is_empty() => {
                    Some(Write::Str(IMAGE, common.image.clone()))
                }
                _ => None,
            };
            if let Some(copy) = copy {
                copy.apply_at(d, &at);
                // The value just changed wins over the copied one.
                w.apply_at(d, &at);
            }
        });
    }

    /// The monitor list above the wallpaper settings: all monitors, each connected one,
    /// and any other with its own picture saved. None with one monitor and nothing saved.
    fn monitor_choices(&self) -> Option<(Vec<MonitorChoice>, MonitorChoice)> {
        let saved = &self.config.wallpaper.monitors;
        if self.monitors.len() < 2 && saved.is_empty() && self.monitor.is_none() {
            return None;
        }
        let all = MonitorChoice {
            name: None,
            label: tr(self.lang, Msg::WallAllMonitors).to_string(),
        };
        let mut list = vec![all.clone()];
        for (name, description) in &self.monitors {
            let label = if description.is_empty() || description == name {
                name.clone()
            } else {
                format!("{name}: {description}")
            };
            list.push(MonitorChoice {
                name: Some(name.clone()),
                label,
            });
        }
        for name in saved.keys().chain(self.monitor.iter()) {
            if !list.iter().any(|c| c.name.as_ref() == Some(name)) {
                list.push(MonitorChoice {
                    name: Some(name.clone()),
                    label: name.clone(),
                });
            }
        }
        let chosen = list
            .iter()
            .find(|c| c.name == self.monitor)
            .cloned()
            .unwrap_or(all);
        Some((list, chosen))
    }

    /// Thumbnails; in single mode (or for one monitor's own picture) they are buttons
    /// and the current image is outlined.
    fn gallery(&self) -> Element<'_, Message> {
        let w = &self.config.wallpaper;
        let pickable = w.mode == WallpaperMode::Single || self.monitor.is_some();
        let current = self.resolve(self.shown_image());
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

    /// The larger text of `[accessibility]`: the whole window grows with it.
    pub fn scale_factor(&self) -> f32 {
        self.config.accessibility.text_scale.get() as f32 / 100.0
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
        // The pages by topic, each group under a small heading (owner's decision).
        let groups: [(Msg, &[(Page, Msg)]); 5] = [
            (
                Msg::GroupLook,
                &[
                    (Page::Wallpaper, Msg::Wallpaper),
                    (Page::Appearance, Msg::Appearance),
                    (Page::Panel, Msg::Panel),
                    (Page::Desktops, Msg::WDesktops),
                    (Page::Notifications, Msg::Notifications),
                ],
            ),
            (
                Msg::GroupScreen,
                &[
                    (Page::Displays, Msg::Displays),
                    (Page::NightLight, Msg::NightLight),
                    (Page::Power, Msg::Power),
                ],
            ),
            (
                Msg::GroupInput,
                &[
                    (Page::Keyboard, Msg::Keyboard),
                    (Page::Mouse, Msg::MouseTouchpad),
                    (Page::Keys, Msg::Shortcuts),
                ],
            ),
            (
                Msg::GroupPrograms,
                &[
                    (Page::DefaultApps, Msg::DefaultApps),
                    (Page::Autostart, Msg::Autostart),
                    (Page::Sets, Msg::Sets),
                    (Page::Terminal, Msg::Terminal),
                    (Page::Amber, Msg::AmberPage),
                    (Page::Plugins, Msg::Plugins),
                    (Page::Kiosk, Msg::Kiosk),
                ],
            ),
            (
                Msg::GroupSystem,
                &[
                    (Page::Accessibility, Msg::Access),
                    (Page::Clock, Msg::DateTime),
                    (Page::Printers, Msg::Printers),
                    (Page::Backup, Msg::Backup),
                    (Page::About, Msg::About),
                ],
            ),
        ];
        let mut sidebar = column![];
        for (i, (group, pages)) in groups.into_iter().enumerate() {
            let top = if i == 0 { 0.0 } else { 10.0 };
            sidebar = sidebar.push(
                container(text(t(group).to_uppercase()).size(11).style(text::secondary))
                    .padding(iced::Padding::new(0.0).top(top).left(10.0)),
            );
            for &(page, label) in pages {
                if page == Page::Sets && !self.sets_here {
                    continue;
                }
                sidebar = sidebar.push(entry(page, label));
            }
        }
        let sidebar = sidebar.spacing(4).padding(12).width(170);
        let content = match self.page {
            Page::Wallpaper => self.wallpaper_page(),
            Page::Clock => self.clock_page(),
            Page::Appearance => self.appearance_page(),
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
            Page::Terminal
            | Page::Amber
            | Page::Keyboard
            | Page::Mouse
            | Page::Keys
            | Page::Power
            | Page::NightLight
            | Page::Kiosk
            | Page::Backup
            | Page::Sets
            | Page::Accessibility
            | Page::Notifications
            | Page::Desktops => {
                let view = match self.page {
                    Page::Power => self.power.view(&self.config, self.lang).map(Message::Power),
                    Page::NightLight => self.night.view(&self.config, self.lang).map(Message::Night),
                    Page::Accessibility => self.access.view(&self.config, self.lang).map(Message::Access),
                    Page::Kiosk => self.kiosk.view(&self.config, self.lang).map(Message::Kiosk),
                    Page::Sets => self.sets_page.view(self.lang).map(Message::Sets),
                    Page::Backup => self.backup.view(self.lang).map(Message::Backup),
                    Page::Notifications => self.notes.view(&self.config, self.lang).map(Message::Notes),
                    Page::Desktops => self.desktops.view(&self.config, self.lang).map(Message::Desktops),
                    Page::Keyboard => self.keyboard.view(&self.config, self.lang).map(Message::Keyboard),
                    Page::Mouse => self.mouse.view(&self.config, self.lang).map(Message::Mouse),
                    Page::Keys => self.keys.view(&self.config, self.lang).map(Message::Keys),
                    Page::Amber => self.amber.view(&self.config, self.lang).map(Message::Amber),
                    _ => self.term.view(&self.config, self.lang).map(Message::Term),
                };
                let page = column![
                    view,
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
            Page::DefaultApps => container(scrollable(
                container(self.defaults.view(self.lang).map(Message::Defaults))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
            Page::Autostart => container(scrollable(
                container(self.autostart.view(self.lang).map(Message::Autostart))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
            Page::About => container(scrollable(
                container(crate::about_page::view(self.lang).map(Message::About))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
            Page::Printers => container(scrollable(
                container(crate::printers_page::view(self.lang).map(Message::Printers))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
            Page::Plugins => container(scrollable(
                column![
                    self.plugins.view(&self.config, self.lang).map(Message::Plugins),
                    self.status_line(),
                ]
                .spacing(16)
                .padding(24)
                .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
            Page::Displays => container(scrollable(
                container(self.displays.view(self.lang).map(Message::Displays))
                    .padding(24)
                    .max_width(640),
            ))
            .height(Length::Fill)
            .into(),
        };
        // An explicit full-window background: iced_tiny_skia 0.14 remembers one background
        // color per surface, not per buffer, so after a theme change the second buffer would
        // repaint only the changed widgets and keep the old background around them. A quad
        // in the theme's color changes with it and damages the whole window in every buffer.
        container(row![
            scrollable(sidebar).height(Length::Fill),
            rule::vertical(1),
            content
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|theme: &Theme| container::Style::default().background(theme.palette().background))
        .into()
    }

    fn wallpaper_page(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let w = &self.wall;
        let following = self.following();

        // With a monitor chosen, None = the same wallpaper as the other monitors.
        let current = (!following).then_some(w.mode);
        let on_mode = |m: Option<WallpaperMode>| m.map_or(Message::MonitorReset, Message::Mode);
        let modes = [
            (Msg::Single, WallpaperMode::Single),
            (Msg::Slideshow, WallpaperMode::Slideshow),
            (Msg::Gradient, WallpaperMode::Gradient),
        ];
        let same = self
            .monitor
            .is_some()
            .then(|| radio(t(Msg::WallSame), None, Some(current), on_mode));
        let mode = modes
            .into_iter()
            .fold(row![].push(same), |r, (label, m)| {
                r.push(radio(t(label), Some(m), Some(current), on_mode))
            })
            .spacing(24)
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(8);

        let source: Element<'_, Message> = match w.mode {
            WallpaperMode::Gradient => self.gradient.view(&w.gradient, lang).map(Message::Gradient),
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
                let (choices, chosen) = self.set_choices();
                let folder = matches!(chosen, SetChoice::Folder(_));
                column![
                    labeled(
                        t(Msg::WallpaperSet),
                        pick_list(choices, Some(chosen), Message::Set).into(),
                    ),
                    if folder {
                        self.field(
                            t(Msg::Directory),
                            row![
                                text_input(&self.dir_hint, &self.dir).on_input(Message::Dir),
                                button(text(t(Msg::Choose))).on_press(Message::Browse(Kind::Directory)),
                            ]
                            .spacing(8),
                            Field::Dir,
                        )
                    } else {
                        self.set_credit()
                    },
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
            r.push(swatch(c, c == w.color, Message::Swatch(c)))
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

        let mut page = column![text(t(Msg::Wallpaper)).size(22), rule::horizontal(1)].spacing(16);
        if let Some((list, chosen)) = self.monitor_choices() {
            page = page.push(labeled(
                t(Msg::WallMonitor),
                pick_list(list, Some(chosen), Message::Monitor)
                    .width(Length::Fill)
                    .into(),
            ));
        }
        let page = if following {
            // The same wallpaper as the others until a mode of its own is chosen.
            page.push(labeled(t(Msg::Mode), mode.into()))
                .push(text(t(Msg::WallMonitorHelp)).style(text::secondary))
        } else if w.mode == WallpaperMode::Gradient {
            // A gradient fills the screen: no pictures to fit, no color around them.
            page.push(labeled(t(Msg::Mode), mode.into())).push(source)
        } else {
            let page = page.push(labeled(t(Msg::Mode), mode.into())).push(source);
            page.push(self.gallery())
                .push(labeled(t(Msg::Fit), pick_list(fits, fit, Message::Fit).into()))
                .push(labeled(t(Msg::Color), color.into()))
        };
        let page = column![
            page,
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
        let ms = 1000 - (jiff::Timestamp::now().subsec_millisecond().clamp(0, 999) as u64);
        Task::perform(
            async move { std::thread::sleep(std::time::Duration::from_millis(ms)) },
            |()| Message::ClockTick,
        )
    }

    /// Saved / the error of the last write.
    fn status_line(&self) -> Element<'_, Message> {
        match &self.status {
            Status::Saved(_) => {
                let words = if self.page == Page::Kiosk {
                    Msg::KioskSaved
                } else {
                    Msg::Saved
                };
                text(tr(self.lang, words)).style(text::success)
            }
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
        let now = jantar_config::time::now();
        let current = self.config.panel.widget.clock.format.as_str();
        let selected = CLOCK_PRESETS.iter().position(|(f, _)| *f == current);
        let presets =
            CLOCK_PRESETS
                .iter()
                .enumerate()
                .fold(column![].spacing(10), |col, (i, (format, label))| {
                    let shown = format!(
                        "{}   {}",
                        t(*label),
                        jantar_config::time::format(format, &now).unwrap_or_default()
                    );
                    col.push(radio(shown, i, selected, Message::ClockPreset))
                });
        let preview = match jantar_config::TimeFormat::try_from(self.clock.trim().to_string()) {
            Ok(f) => jantar_config::time::format(f.as_str(), &now).unwrap_or_default(),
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
            text(t(Msg::DateTime)).size(22),
            rule::horizontal(1),
            self.system_time(),
            text(t(Msg::ClockPanel)).size(18),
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

    /// The computer's time zone and time (timedated).
    fn system_time(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let time = &self.time;
        let state = match &time.state {
            None => return text(t(Msg::Loading)).into(),
            Some(Err(e)) => {
                return text(format!("{}: {e}", t(Msg::TimeNoService)))
                    .style(text::secondary)
                    .into();
            }
            Some(Ok(s)) => s,
        };
        let idle = !time.busy;
        let zone = combo_box(&self.zones, t(Msg::TimeZone), Some(&state.zone), |z| {
            Message::Time(datetime_page::Message::Zone(z))
        })
        .width(320);
        let mut col = column![labeled(t(Msg::TimeZone), zone.into())].spacing(16);
        if state.can_ntp {
            col = col.push(
                checkbox(state.ntp)
                    .label(t(Msg::TimeNtp))
                    .on_toggle_maybe(idle.then_some(|on| Message::Time(datetime_page::Message::Ntp(on)))),
            );
        }
        if let (true, Some(server)) = (state.ntp, &state.server) {
            col = col.push(labeled(t(Msg::TimeServer), self.time_server(server)));
        }
        if !state.ntp {
            let set = button(text(t(Msg::TimeSet)))
                .on_press_maybe(idle.then_some(Message::Time(datetime_page::Message::SetTime)));
            let manual = row![
                text_input("2026-12-13 14:05", &time.time_text)
                    .on_input(|s| Message::Time(datetime_page::Message::TimeText(s)))
                    .on_submit(Message::Time(datetime_page::Message::SetTime))
                    .width(220),
                set,
            ]
            .spacing(8)
            .align_y(iced::Center);
            col = col.push(labeled(t(Msg::TimeManual), manual.into()));
        }
        match time.error.as_deref() {
            Some("") => col = col.push(text(t(Msg::TimeBadFormat)).style(text::danger)),
            Some(e) => col = col.push(text(e.to_string()).style(text::danger)),
            None => {}
        }
        col.push(text(t(Msg::TimeHelp)).size(12).style(text::secondary))
            .into()
    }

    /// The field for a time server of one's own, and which one is in use.
    fn time_server<'a>(&'a self, server: &'a crate::time_server::Server) -> Element<'a, Message> {
        use datetime_page::{Message as Time, ServerError};
        let t = |m| tr(self.lang, m);
        let time = &self.time;
        let idle = !time.busy;
        let first = server.system.first().map_or("", String::as_str);
        let entry = row![
            text_input(first, &time.server_text)
                .on_input(|s| Message::Time(Time::ServerText(s)))
                .on_submit(Message::Time(Time::SetServer))
                .width(220),
            button(text(t(Msg::TimeSet))).on_press_maybe(idle.then_some(Message::Time(Time::SetServer))),
        ]
        .spacing(8)
        .align_y(iced::Center);
        let mut col = column![entry].spacing(8);
        if !server.own.is_empty() {
            col = col.push(
                button(text(t(Msg::TimeServerDefault)).size(13))
                    .style(button::secondary)
                    .on_press_maybe(idle.then_some(Message::Time(Time::ResetServer))),
            );
        }
        if let Some(e) = &time.server_error {
            let words = match e {
                ServerError::BadName => t(Msg::TimeBadServer),
                ServerError::NoPkexec => t(Msg::TimeNoPkexec),
                ServerError::Other(e) => e.as_str(),
            };
            col = col.push(text(words).size(13).style(text::danger));
        }
        if server.silent {
            col = col.push(text(t(Msg::TimeServerSilent).replace("{}", &server.own)).size(13));
        }
        if let Some(used) = &server.used {
            col = col.push(text(t(Msg::TimeServerUsed).replace("{}", used)).size(13));
        }
        let mut names = server
            .system
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if server.system.len() > 2 {
            names.push('…');
        }
        let help = t(Msg::TimeServerHelp);
        let help = if names.is_empty() {
            help.replace(" ({})", "")
        } else {
            help.replace("{}", &names)
        };
        col.push(text(help).size(12).style(text::secondary)).into()
    }

    /// Color scheme and accent.
    fn appearance_page(&self) -> Element<'_, Message> {
        let lang = self.lang;
        let t = |m| tr(lang, m);
        let theme = &self.config.theme;
        let schemes = Scheme::ALL.iter().fold(row![].spacing(12), |r, &scheme| {
            let selected = scheme == theme.scheme;
            let label = match scheme {
                Scheme::Jantar => Msg::SchemeJantar,
                Scheme::Light => Msg::SchemeLight,
                Scheme::Dark => Msg::SchemeDark,
                Scheme::Contrast => Msg::SchemeContrast,
            };
            // The current accent shows on the chosen scheme, the scheme's own on the others.
            let [accent, bg, fg] = scheme.colors();
            let colors = if selected {
                [theme.accent, theme.background, theme.foreground]
            } else {
                [accent, bg, fg]
            };
            r.push(
                button(
                    column![
                        preview(colors, self.config.wallpaper.color),
                        text(t(label)).size(13)
                    ]
                    .spacing(6),
                )
                .padding(6)
                .on_press(Message::Scheme(scheme))
                .style(move |th: &Theme, status| button::Style {
                    background: match status {
                        button::Status::Hovered => {
                            Some(Background::Color(th.palette().primary.scale_alpha(0.12)))
                        }
                        _ => None,
                    },
                    text_color: th.palette().text,
                    border: Border {
                        color: if selected {
                            th.palette().primary
                        } else {
                            IColor::TRANSPARENT
                        },
                        width: 2.0,
                        radius: 6.0.into(),
                    },
                    ..button::Style::default()
                }),
            )
        });
        let swatches = ACCENTS.iter().fold(row![].spacing(6), |r, &c| {
            r.push(swatch(c, c == theme.accent, Message::Accent(c)))
        });
        let from_wallpaper = button(text(t(Msg::FromWallpaper)))
            .on_press_maybe(self.wallpaper_image().map(|_| Message::AccentFromWallpaper));
        let accent = column![
            swatches,
            row![
                self.field(
                    "",
                    text_input("#e8a030", &self.accent)
                        .on_input(Message::AccentText)
                        .width(120),
                    Field::Accent,
                ),
                from_wallpaper,
            ]
            .spacing(8),
        ]
        .spacing(8);
        let page = column![
            text(t(Msg::Appearance)).size(22),
            rule::horizontal(1),
            text(t(Msg::Scheme)),
            schemes,
            self.config
                .accessibility
                .high_contrast
                .then(|| text(t(Msg::AccessContrastNote)).size(13)),
            labeled(t(Msg::Accent), accent.into()),
            text(t(Msg::AccentHelp)).size(12).style(text::secondary),
            checkbox(theme.qt)
                .label(t(Msg::QtColors))
                .on_toggle(Message::QtColors),
            text(t(Msg::QtColorsHelp)).size(12).style(text::secondary),
            rule::horizontal(1),
            self.windows.view(&self.config, lang).map(Message::Windows),
            rule::horizontal(1),
            self.cursor.view(&self.config, lang).map(Message::Cursor),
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

impl App {
    /// The list of image sources and the current one.
    fn set_choices(&self) -> (Vec<SetChoice>, SetChoice) {
        let t = |m| tr(self.lang, m);
        let s = &self.wall.slideshow;
        let auto_name = self.sources().1;
        let mut choices = vec![SetChoice::Auto(format!("{} ({auto_name})", t(Msg::SetAuto)))];
        choices.extend(
            self.sets
                .iter()
                .zip(&self.set_counts)
                .map(|(set, &count)| SetChoice::Set {
                    id: set.id.clone(),
                    name: set.name(self.lang).to_string(),
                    count,
                }),
        );
        choices.push(SetChoice::Folder(t(Msg::OwnFolder)));
        let chosen = if self.own_folder || !s.dir.is_empty() {
            choices.last().cloned()
        } else {
            choices
                .iter()
                .find(|c| matches!(c, SetChoice::Set { id, .. } if *id == s.set))
                .cloned()
        };
        let chosen = chosen.unwrap_or_else(|| choices[0].clone());
        (choices, chosen)
    }

    /// Author and license of the set on screen, or a hint where to get sets.
    fn set_credit(&self) -> Element<'_, Message> {
        let t = |m| tr(self.lang, m);
        let shown = self.gallery_dir();
        let line = match self.sets.iter().find(|s| Some(&s.dir) == shown.as_ref()) {
            Some(set) if !set.author.is_empty() || !set.license.is_empty() => {
                [set.author.as_str(), set.license.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
            Some(_) => return space().height(0).into(),
            None if self.sets.is_empty() => t(Msg::NoSets).to_string(),
            None => return space().height(0).into(),
        };
        text(line).size(12).into()
    }
}

const MODE: &[&str] = &["wallpaper", "mode"];
const IMAGE: &[&str] = &["wallpaper", "image"];
const COLOR: &[&str] = &["wallpaper", "color"];
const DIR: &[&str] = &["wallpaper", "slideshow", "dir"];
const SET: &[&str] = &["wallpaper", "slideshow", "set"];

/// `keys` of `[wallpaper]` moved to `[wallpaper.monitors.<name>]`.
fn under_monitor(name: &str, keys: &[&str]) -> Vec<String> {
    match keys {
        ["wallpaper", rest @ ..] => ["wallpaper", "monitors", name]
            .into_iter()
            .chain(rest.iter().copied())
            .map(str::to_string)
            .collect(),
        other => other.iter().map(|k| (*k).to_string()).collect(),
    }
}

/// All of `[wallpaper.slideshow]`, written out.
fn slideshow_write(s: &jantar_config::Slideshow) -> Write {
    Write::Batch(vec![
        Write::Str(DIR, s.dir.clone()),
        Write::Str(SET, s.set.clone()),
        Write::Str(&["wallpaper", "slideshow", "interval"], s.interval.to_string()),
        Write::Str(
            &["wallpaper", "slideshow", "transition"],
            s.transition.as_str().into(),
        ),
        Write::Int(
            &["wallpaper", "slideshow", "transition_ms"],
            i64::from(s.transition_ms.get()),
        ),
        Write::Bool(&["wallpaper", "slideshow", "shuffle"], s.shuffle),
    ])
}

/// All of `[wallpaper.gradient]`, written out.
fn gradient_write(g: &jantar_config::Gradient) -> Write {
    Write::Batch(vec![
        Write::List(
            &["wallpaper", "gradient", "colors"],
            g.colors.as_slice().iter().map(Color::to_string).collect(),
        ),
        Write::Str(&["wallpaper", "gradient", "kind"], g.kind.as_str().into()),
        Write::Int(&["wallpaper", "gradient", "angle"], i64::from(g.angle.get())),
    ])
}

/// `$XDG_PICTURES_DIR/Tapety`, with the home directory shown as `~`.
fn default_slideshow_dir() -> String {
    let Some(dir) = jantar_config::pictures_dir().map(|d| d.join(jantar_config::SLIDESHOW_SUBDIR)) else {
        return jantar_config::SLIDESHOW_SUBDIR.into();
    };
    jantar_config::portable_path(&dir)
}

/// A color square to click; the selected one has an accent border.
fn swatch<'a>(c: Color, selected: bool, on: Message) -> Element<'a, Message> {
    button(space().width(22).height(22))
        .padding(0)
        .on_press(on)
        .style(move |theme: &Theme, _| button::Style {
            background: Some(Background::Color(icolor(c))),
            border: Border {
                // The text color: the accent swatch is the accent itself, and white
                // edges vanish on a light scheme.
                color: if selected {
                    theme.palette().text
                } else {
                    theme.palette().text.scale_alpha(0.25)
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: 4.0.into(),
            },
            ..button::Style::default()
        })
        .into()
}

/// A small picture of the desktop in these colors (accent, background, foreground): the
/// wallpaper, an open menu with a highlighted row and the panel.
fn preview<'a>([accent, bg, fg]: [Color; 3], wallpaper: Color) -> Element<'a, Message> {
    let fill = |c: Color| move |_: &Theme| container::Style::default().background(icolor(c));
    let bar = |c: Color, w: f32| container(space().width(w).height(4)).style(fill(c));
    let menu = container(
        column![
            bar(fg, 32.0),
            container(bar(bg, 26.0)).padding([3, 3]).style(fill(accent)),
            bar(fg, 24.0),
            bar(fg, 36.0),
        ]
        .spacing(4),
    )
    .padding(5)
    .style(fill(bg));
    let panel = container(
        row![
            container(space().width(10).height(10)).style(fill(accent)),
            space().width(Length::Fill),
            bar(fg, 18.0),
        ]
        .align_y(iced::Center),
    )
    .padding([3, 4])
    .width(Length::Fill)
    .style(fill(bg));
    container(column![
        container(menu).padding([6, 8]).height(Length::Fill),
        panel
    ])
    .width(104)
    .height(68)
    .style(fill(wallpaper))
    .into()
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
        let _ = app.update(Message::Mode(WallpaperMode::Single));
        assert!(matches!(app.status, Status::Error(_)));
        assert_eq!(app.config.wallpaper.mode, WallpaperMode::Slideshow);
        // Invalid text is kept in the field and not written.
        let _ = app.update(Message::Interval("10 minutes".into()));
        assert_eq!(app.interval, "10 minutes");
        assert!(matches!(app.status, Status::Field(Field::Interval, _)));
    }

    #[test]
    fn a_monitor_gets_its_own_mode() {
        let dir = std::env::temp_dir().join(format!("jantar-monitor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("jantar.toml");
        let text =
            "version = 1\n\n[wallpaper]\nmode = \"gradient\"\n\n[wallpaper.slideshow]\ninterval = \"5m\"\n";
        let doc = ConfigDoc::from_text(&path, text).expect("parses");
        let config = doc.config().expect("valid");
        let mut app = App::new(doc, config, Lang::En);
        let _ = app.update(Message::Monitor(MonitorChoice {
            name: Some("DP-1".into()),
            label: String::new(),
        }));
        assert!(app.following());
        // Its own slideshow starts as a copy of the common one.
        let _ = app.update(Message::Mode(WallpaperMode::Slideshow));
        let _ = app.update(Message::Shuffle(false));
        let own = app.config.wallpaper.own("DP-1").expect("own wallpaper");
        assert_eq!(own.mode, WallpaperMode::Slideshow);
        assert_eq!(own.slideshow.interval.to_string(), "5m");
        assert!(!own.slideshow.shuffle);
        assert_eq!(app.interval, "5m");
        // The common settings stay.
        assert_eq!(app.config.wallpaper.mode, WallpaperMode::Gradient);
        assert!(app.config.wallpaper.slideshow.shuffle);
        // "Same as the other monitors" drops its table.
        let _ = app.update(Message::MonitorReset);
        assert!(app.following());
        assert!(app.config.wallpaper.monitors.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_goes_away() {
        let dir = std::env::temp_dir().join(format!("jantar-saved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let doc = ConfigDoc::from_text(&dir.join("jantar.toml"), "version = 1\n").expect("parses");
        let config = doc.config().expect("valid");
        let mut app = App::new(doc, config, Lang::En);
        let _ = app.update(Message::Mode(WallpaperMode::Single));
        assert_eq!(app.status, Status::Saved(1));
        let _ = app.update(Message::Mode(WallpaperMode::Slideshow));
        // The first save's timer does not clear the second save's message.
        let _ = app.update(Message::SavedShown(1));
        assert_eq!(app.status, Status::Saved(2));
        let _ = app.update(Message::SavedShown(2));
        assert_eq!(app.status, Status::Idle);
        // Another page does not show the last page's "Saved".
        let _ = app.update(Message::Mode(WallpaperMode::Single));
        let _ = app.update(Message::Page(Page::Clock));
        assert_eq!(app.status, Status::Idle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scheme_brings_back_its_own_colors() {
        let dir = std::env::temp_dir().join(format!("jantar-scheme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("jantar.toml");
        let text = "version = 1\n\n[theme]\naccent = \"#ff0000\"\nbackground = \"#000000\"\nfont_size = 15\n";
        let doc = ConfigDoc::from_text(&path, text).expect("parses");
        let config = doc.config().expect("valid");
        let mut app = App::new(doc, config, Lang::En);
        // The returned task (telling GTK/Qt) is not run in the test.
        let _ = app.update(Message::Scheme(Scheme::Light));
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(app.config.theme.scheme, Scheme::Light);
        assert_eq!(app.config.theme.accent, Scheme::Light.colors()[0]);
        assert_eq!(app.accent, Scheme::Light.colors()[0].to_string());
        // The other settings stay.
        assert_eq!(app.config.theme.font_size.get(), 15);
        // An accent of one's own on top of the scheme.
        let _ = app.update(Message::Accent(ACCENTS[2]));
        assert_eq!(app.config.theme.accent, ACCENTS[2]);
        assert_eq!(app.config.theme.background, Scheme::Light.colors()[1]);
        let _ = app.update(Message::AccentText("nope".into()));
        assert!(matches!(app.status, Status::Field(Field::Accent, _)));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(written.contains("scheme = \"light\""), "{written}");
        assert!(!written.contains("background"), "{written}");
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
