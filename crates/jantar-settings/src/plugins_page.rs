//! The "Plugins" page: the installed plugins (on the panel or desktop, their settings,
//! updates, removal), the plugins of the catalog to install, and the user's own.
//!
//! Plugin settings are a form built from the plugin's `plugin.toml`, written to
//! `[plugins.<name>]` in `jantar.toml`. Installing and removing change the user's plugin
//! directory (`~/.local/share/jantar/plugins`); the running shell is told over its socket
//! so a new plugin can be placed at once.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use iced::widget::{
    button, column, container, image, pick_list, row, rule, space, text, text_input, toggler,
};
use iced::{Element, Length, Task};
use jantar_config::edit::ConfigDoc;
use jantar_config::plugin_manifest::{Category, Manifest, Place, Setting, SettingKind};
use jantar_config::{Config, Lang, ScreensaverAnimation, Tile, TileSize};
use jantar_xdg::catalog::{self, Catalog, Entry, Index, Origin};
use jantar_xdg::icons::Icons;

use crate::autostart_page::{handle, render_icon};
use crate::remote_login::{self, RemoteLogin};
use crate::tr::{Msg, tr};

/// Panel widgets a new plugin is put in front of (the right end of the panel).
pub const RIGHT_END: [&str; 9] = [
    "tray",
    "clipboard",
    "disks",
    "volume",
    "bluetooth",
    "network",
    "battery",
    "clock",
    "notifications",
];

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Loaded),
    /// The catalog with its plugins' icons.
    Catalog(Result<(Index, Icons_), String>),
    /// Fetch the catalog again and read the plugin directories.
    Refresh,
    Panel(String, bool),
    Desktop(String, bool),
    /// A plugin's column in amber (`"<plugin>.<column>"`) shown or hidden.
    AmberColumn(String, bool),
    /// A plugin as the screensaver's animation, or none.
    Screensaver(String, bool),
    /// Which plugins the lists show.
    Filter(Filter),
    /// Show or hide a plugin's settings.
    Expand(String),
    /// A text or number field of a setting was edited: (plugin, key, text).
    Text(String, String, String),
    Bool(String, String, bool),
    Choose(String, String, Option_),
    /// Remove `[plugins.<name>]`.
    Defaults(String),
    Install(String),
    Remove(String),
    /// An install, update or removal finished: (plugin, removed, result).
    Done(String, bool, Result<(), String>),
    /// The remote desktop's login and password.
    Remote(remote_login::Message),
    NewPlugin,
    OpenFolder,
}

/// Rendered icons by name.
pub type Icons_ = HashMap<String, Option<PluginIcon>>;

/// A choice of a `choice` setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Option_ {
    value: String,
    label: String,
}

impl fmt::Display for Option_ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// The installed plugins, read when the page opens.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    rows: Vec<Row>,
    icons: HashMap<String, Option<PluginIcon>>,
}

#[derive(Debug, Clone)]
struct Row {
    name: String,
    origin: Origin,
    /// Its `plugin.toml` (a single-file plugin has none: shown on the panel, no settings).
    manifest: Manifest,
    /// `plugin.toml` could not be read.
    broken: Option<String>,
}

#[derive(Debug, Clone, Default)]
enum CatalogState {
    #[default]
    Idle,
    Loading,
    Ready(Index),
    Failed(String),
}

/// A change of `jantar.toml` the page asks for.
pub enum Edit {
    Value(String, String, Value),
    Defaults(String),
    Widgets(Vec<String>),
    Tiles(Vec<Tile>),
    /// `[amber] columns`.
    AmberColumns(Vec<String>),
    /// A removed plugin leaves the panel, the desktop and amber's columns.
    Detach(Vec<String>, Vec<Tile>, Vec<String>, ScreensaverAnimation),
    /// `[screensaver] animation`.
    Animation(ScreensaverAnimation),
}

/// Which plugins the lists show: all, those for the panel and the desktop, or those for
/// amber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Desktop,
    Amber,
}

impl Filter {
    /// Whether a plugin shown in `places` passes.
    fn passes<'a>(self, mut places: impl Iterator<Item = &'a str>) -> bool {
        match self {
            Filter::All => true,
            Filter::Desktop => places.any(|p| matches!(p, "panel" | "desktop" | "screensaver")),
            Filter::Amber => places.any(|p| p == "amber"),
        }
    }
}

impl Filter {
    /// The sections the lists are split into: panel and desktop, then amber.
    fn sections(self) -> &'static [Filter] {
        match self {
            Filter::All => &[Filter::Desktop, Filter::Amber],
            Filter::Desktop => &[Filter::Desktop],
            Filter::Amber => &[Filter::Amber],
        }
    }

    fn title(self) -> Msg {
        match self {
            Filter::All => Msg::PluginsFilterAll,
            Filter::Desktop => Msg::PluginsFilterDesktop,
            Filter::Amber => Msg::PluginsSectionAmber,
        }
    }
}

fn category_name(c: Category) -> Msg {
    match c {
        Category::Remote => Msg::CategoryRemote,
        Category::System => Msg::CategorySystem,
        Category::Information => Msg::CategoryInformation,
        Category::Tools => Msg::CategoryTools,
        Category::Media => Msg::CategoryMedia,
        Category::Fun => Msg::CategoryFun,
        Category::Images => Msg::CategoryImages,
        Category::Documents => Msg::CategoryDocuments,
        Category::Other => Msg::CategoryOther,
    }
}

/// Plugins of one section under their categories' headings, in the categories' order
/// (by title within one); none: None.
fn grouped<'a>(
    mut items: Vec<(Category, String, Element<'a, Message>)>,
    lang: Lang,
) -> Option<Element<'a, Message>> {
    if items.is_empty() {
        return None;
    }
    items.sort_by_key(|a| (a.0, a.1.to_lowercase()));
    let mut list = column![].spacing(14);
    let mut last = None;
    for (c, _, item) in items {
        if last != Some(c) {
            last = Some(c);
            list = list.push(
                text(tr(lang, category_name(c)).to_uppercase())
                    .size(11)
                    .style(text::secondary),
            );
        }
        list = list.push(item);
    }
    Some(list.into())
}

/// A section's heading (panel and desktop, or amber) when both are shown.
fn section_heading<'a>(section: Filter, filter: Filter, lang: Lang) -> Option<Element<'a, Message>> {
    (filter == Filter::All).then(|| text(tr(lang, section.title())).size(14).into())
}

fn place_name(p: Place) -> &'static str {
    match p {
        Place::Panel => "panel",
        Place::Desktop => "desktop",
        Place::Screensaver => "screensaver",
        Place::Amber => "amber",
    }
}

pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl Edit {
    pub fn apply(self, d: &mut ConfigDoc) {
        match self {
            Edit::Value(name, key, v) => {
                let keys = ["plugins", name.as_str(), key.as_str()];
                match v {
                    Value::Str(s) => d.set(&keys, s),
                    Value::Int(i) => d.set(&keys, i),
                    Value::Float(f) => d.set(&keys, f),
                    Value::Bool(b) => d.set(&keys, b),
                }
            }
            Edit::Defaults(name) => d.remove(&["plugins", &name]),
            Edit::Widgets(w) => d.set_strings(&["panel", "widgets"], &w),
            Edit::Tiles(t) => d.set_tiles(&t),
            Edit::AmberColumns(c) => d.set_strings(&["amber", "columns"], &c),
            Edit::Animation(a) => d.set(&["screensaver", "animation"], a.name()),
            Edit::Detach(w, t, c, a) => {
                d.set_strings(&["panel", "widgets"], &w);
                d.set_tiles(&t);
                d.set_strings(&["amber", "columns"], &c);
                d.set(&["screensaver", "animation"], a.name());
            }
        }
    }
}

#[derive(Default)]
pub struct PluginsPage {
    loaded: Option<Loaded>,
    catalog: CatalogState,
    catalog_icons: Icons_,
    /// Plugins whose settings are shown.
    expanded: HashSet<String>,
    /// Fields being typed, (plugin, key) → text, kept while the text is not a valid value.
    drafts: HashMap<(String, String), String>,
    /// Plugins being installed or removed.
    busy: HashSet<String>,
    error: Option<String>,
    filter: Filter,
    remote: RemoteLogin,
}

impl PluginsPage {
    /// Read the plugins and fetch the catalog when the page is shown.
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        match self.loaded.as_mut() {
            Some(loaded) => refresh(loaded),
            None => tasks.push(Task::perform(async { load() }, Message::Loaded)),
        }
        if matches!(self.catalog, CatalogState::Idle | CatalogState::Failed(_)) {
            tasks.push(self.fetch());
        }
        Task::batch(tasks)
    }

    fn fetch(&mut self) -> Task<Message> {
        self.catalog = CatalogState::Loading;
        Task::perform(
            async {
                let index = Catalog::new().index()?;
                let mut theme: Option<Icons> = None;
                let icons = index
                    .plugins
                    .iter()
                    .filter_map(|e| e.icon.clone())
                    .map(|name| {
                        let icon = plugin_icon(theme.get_or_insert_with(Icons::new), &name);
                        (name, icon)
                    })
                    .collect();
                Ok((index, icons))
            },
            Message::Catalog,
        )
    }

    pub fn update(&mut self, message: Message, config: &Config) -> (Task<Message>, Option<Edit>) {
        let none = |e| (Task::none(), e);
        match message {
            Message::Loaded(loaded) => {
                self.loaded = Some(loaded);
                none(None)
            }
            Message::Catalog(result) => {
                self.catalog = match result {
                    Ok((index, icons)) => {
                        self.catalog_icons = icons;
                        CatalogState::Ready(index)
                    }
                    Err(e) => CatalogState::Failed(e),
                };
                none(None)
            }
            Message::Refresh => {
                if let Some(loaded) = self.loaded.as_mut() {
                    refresh(loaded);
                }
                (self.fetch(), None)
            }
            Message::Panel(name, on) => {
                let mut w = config.panel.widgets.clone();
                if on {
                    if !w.contains(&name) {
                        let at = w.iter().position(|x| RIGHT_END.contains(&x.as_str()));
                        w.insert(at.unwrap_or(w.len()), name);
                    }
                } else {
                    w.retain(|x| *x != name);
                }
                none(Some(Edit::Widgets(w)))
            }
            Message::Desktop(name, on) => {
                let mut tiles = config.desktop.tiles.clone();
                if on {
                    let multiple = self.row(&name).is_some_and(|r| r.manifest.multiple);
                    let id = multiple.then(|| jantar_config::new_tile_id(&tiles));
                    tiles.push(new_tile(&tiles, name, id));
                } else {
                    tiles.retain(|t| t.plugin != name);
                }
                none(Some(Edit::Tiles(tiles)))
            }
            Message::Screensaver(name, on) => none(Some(Edit::Animation(if on {
                ScreensaverAnimation::Plugin(name)
            } else {
                ScreensaverAnimation::None
            }))),
            Message::AmberColumn(key, on) => none(Some(Edit::AmberColumns(crate::amber_page::toggled(
                &config.amber.columns,
                &key,
                on,
            )))),
            Message::Filter(f) => {
                self.filter = f;
                none(None)
            }
            Message::Expand(name) => {
                let remote = name == remote_login::PLUGIN;
                if self.expanded.remove(&name) {
                    if remote {
                        self.remote.closed();
                    }
                } else {
                    self.expanded.insert(name);
                    if remote {
                        return (self.remote.opened().map(Message::Remote), None);
                    }
                }
                none(None)
            }
            Message::Text(name, key, s) => {
                let edit = self
                    .setting(&name, &key)
                    .and_then(|setting| parse(setting, &s))
                    .map(|v| Edit::Value(name.clone(), key.clone(), v));
                // The field keeps what was typed ("1." on the way to "1.5"), valid or not;
                // a valid value is saved at once.
                self.drafts.insert((name, key), s);
                none(edit)
            }
            Message::Bool(name, key, b) => none(Some(Edit::Value(name, key, Value::Bool(b)))),
            Message::Choose(name, key, c) => none(Some(Edit::Value(name, key, Value::Str(c.value)))),
            Message::Defaults(name) => {
                self.drafts.retain(|(n, _), _| *n != name);
                none(Some(Edit::Defaults(name)))
            }
            Message::Install(name) => {
                let CatalogState::Ready(index) = &self.catalog else {
                    return none(None);
                };
                let Some(entry) = index.get(&name).cloned() else {
                    return none(None);
                };
                self.busy.insert(name.clone());
                self.error = None;
                let task = Task::perform(
                    async move {
                        let r = Catalog::new().install(&entry).map(|_| ());
                        tell_shell();
                        r
                    },
                    move |r| Message::Done(name.clone(), false, r),
                );
                (task, None)
            }
            Message::Remove(name) => {
                self.busy.insert(name.clone());
                self.error = None;
                let n = name.clone();
                let task = Task::perform(
                    async move {
                        let r = catalog::remove(&n);
                        tell_shell();
                        r
                    },
                    move |r| Message::Done(name.clone(), true, r),
                );
                (task, None)
            }
            Message::Done(name, removed, result) => {
                self.busy.remove(&name);
                if let Some(loaded) = self.loaded.as_mut() {
                    refresh(loaded);
                }
                if let Err(e) = result {
                    self.error = Some(format!("{name}: {e}"));
                    return none(None);
                }
                // Gone for good (not a system plugin of the same name under it): off the
                // panel and the desktop.
                let still_there = self.row(&name).is_some();
                if removed && !still_there {
                    self.expanded.remove(&name);
                    let mut w = config.panel.widgets.clone();
                    w.retain(|x| *x != name);
                    let mut t = config.desktop.tiles.clone();
                    t.retain(|x| x.plugin != name);
                    let mut c = config.amber.columns.clone();
                    c.retain(|k| k.split_once('.').is_none_or(|(p, _)| p != name));
                    let saver = &config.screensaver.animation;
                    let a = match saver {
                        ScreensaverAnimation::Plugin(p) if *p == name => ScreensaverAnimation::None,
                        other => other.clone(),
                    };
                    if w != config.panel.widgets
                        || t != config.desktop.tiles
                        || c != config.amber.columns
                        || a != *saver
                    {
                        return none(Some(Edit::Detach(w, t, c, a)));
                    }
                }
                none(None)
            }
            Message::Remote(m) => (self.remote.update(m).map(Message::Remote), None),
            Message::NewPlugin => {
                match new_plugin() {
                    Ok(script) => {
                        open(&script);
                        if let Some(loaded) = self.loaded.as_mut() {
                            refresh(loaded);
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
                none(None)
            }
            Message::OpenFolder => {
                match catalog::user_dir() {
                    Some(dir) => match std::fs::create_dir_all(&dir) {
                        Ok(()) => open(&dir),
                        Err(e) => self.error = Some(format!("{}: {e}", dir.display())),
                    },
                    None => self.error = Some("no home directory".into()),
                }
                none(None)
            }
        }
    }

    fn row(&self, name: &str) -> Option<&Row> {
        self.loaded.as_ref()?.rows.iter().find(|r| r.name == name)
    }

    fn setting(&self, name: &str, key: &str) -> Option<&Setting> {
        self.row(name)?.manifest.settings.iter().find(|s| s.key == key)
    }

    fn index(&self) -> Option<&Index> {
        match &self.catalog {
            CatalogState::Ready(index) => Some(index),
            _ => None,
        }
    }

    pub fn view<'a>(&'a self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let mut page = column![
            row![
                text(t(Msg::Plugins)).size(22).width(Length::Fill),
                button(text(t(Msg::Refresh)).size(12))
                    .style(button::text)
                    .on_press(Message::Refresh),
            ]
            .align_y(iced::Center),
            rule::horizontal(1),
            text(t(Msg::PluginsHelp)).size(12).style(text::secondary),
        ]
        .spacing(16);
        if let Some(e) = &self.error {
            page = page.push(text(e.clone()).style(text::danger));
        }
        let Some(loaded) = &self.loaded else {
            return page.push(text(t(Msg::Loading))).into();
        };

        let choice = |f: Filter, m| {
            button(text(t(m)).size(13))
                .style(if self.filter == f {
                    button::primary
                } else {
                    button::secondary
                })
                .on_press(Message::Filter(f))
        };
        page = page.push(
            row![
                choice(Filter::All, Msg::PluginsFilterAll),
                choice(Filter::Desktop, Msg::PluginsFilterDesktop),
                choice(Filter::Amber, Msg::PluginsFilterAmber),
            ]
            .spacing(8),
        );
        page = page.push(heading(t(Msg::PluginsInstalled)));
        for &section in self.filter.sections() {
            let items = loaded
                .rows
                .iter()
                .filter(|r| section.passes(r.manifest.places.iter().map(|p| place_name(*p))))
                .map(|r| {
                    let icon = r
                        .manifest
                        .icon
                        .as_ref()
                        .and_then(|i| loaded.icons.get(i))
                        .cloned()
                        .flatten();
                    let title = match r.manifest.title.get(lang) {
                        "" => r.name.clone(),
                        s => s.to_owned(),
                    };
                    // An older copy without a category takes the catalog's.
                    let category = match (r.manifest.category, self.index().and_then(|i| i.get(&r.name))) {
                        (Category::Other, Some(e)) => Category::from_name(&e.category),
                        (c, _) => c,
                    };
                    (category, title, self.installed_view(r, icon, config, lang))
                })
                .collect();
            if let Some(list) = grouped(items, lang) {
                if let Some(h) = section_heading(section, self.filter, lang) {
                    page = page.push(h);
                }
                page = page.push(list);
            }
        }

        page = page.push(heading(t(Msg::PluginsAvailable)));
        page = page.push(self.catalog_view(loaded, config, lang));

        page = page.push(heading(t(Msg::PluginsOwn)));
        let dir = catalog::user_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        page = page.push(
            text(format!("{} {dir}", t(Msg::PluginsOwnHelp)))
                .size(12)
                .style(text::secondary),
        );
        page = page.push(
            row![
                button(text(t(Msg::NewPlugin))).on_press(Message::NewPlugin),
                button(text(t(Msg::OpenFolder)))
                    .style(button::secondary)
                    .on_press(Message::OpenFolder),
            ]
            .spacing(10),
        );
        page.into()
    }

    fn installed_view<'a>(
        &'a self,
        r: &'a Row,
        icon: Option<PluginIcon>,
        config: &'a Config,
        lang: Lang,
    ) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let m = &r.manifest;
        let title = if m.title.is_empty() {
            r.name.clone()
        } else {
            m.title.get(lang).to_owned()
        };
        let origin = match &r.origin {
            Origin::System => t(Msg::OriginSystem).to_owned(),
            Origin::Catalog(_) => t(Msg::OriginCatalog).to_owned(),
            Origin::Own => t(Msg::OriginOwn).to_owned(),
        };
        let version = match &r.origin {
            Origin::Catalog(v) if !v.is_empty() => v.clone(),
            _ => m.version.clone(),
        };
        let about = [r.name.as_str(), version.as_str(), origin.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let mut words = column![text(title), text(about).size(12).style(text::secondary)].spacing(2);
        let description = m.description.get(lang);
        if !description.is_empty() {
            words = words.push(text(description).size(12));
        }
        if let Some(e) = &r.broken {
            words = words.push(text(format!("plugin.toml: {e}")).size(12).style(text::danger));
        }
        let busy = self.busy.contains(&r.name);
        let mut buttons = row![].spacing(6);
        if !m.settings.is_empty() {
            buttons = buttons.push(
                button(text(t(Msg::PluginSettings)).size(12))
                    .style(button::text)
                    .on_press(Message::Expand(r.name.clone())),
            );
        }
        let newer = match (&r.origin, self.index().and_then(|i| i.get(&r.name))) {
            (Origin::Catalog(have), Some(e)) if *have != e.version => Some(e.version.clone()),
            _ => None,
        };
        if let Some(v) = newer {
            buttons = buttons.push(
                button(text(format!("{} {v}", t(Msg::PluginUpdate))).size(12))
                    .on_press_maybe((!busy).then(|| Message::Install(r.name.clone()))),
            );
        }
        if r.origin != Origin::System {
            buttons = buttons.push(
                button(text(t(Msg::Remove)).size(12))
                    .style(button::text)
                    .on_press_maybe((!busy).then(|| Message::Remove(r.name.clone()))),
            );
        }
        let head = row![
            icon_view(icon, is_dark(config)),
            container(words).width(Length::Fill),
            buttons
        ]
        .spacing(12)
        .align_y(iced::alignment::Vertical::Top);

        let mut places = row![].spacing(24);
        if m.shows_on(Place::Panel) {
            let name = r.name.clone();
            places = places.push(
                toggler(config.panel.widgets.contains(&r.name))
                    .label(t(Msg::OnPanel))
                    .text_size(14)
                    .on_toggle(move |on| Message::Panel(name.clone(), on)),
            );
        }
        if m.shows_on(Place::Desktop) {
            let name = r.name.clone();
            places = places.push(
                toggler(config.desktop.tiles.iter().any(|x| x.plugin == r.name))
                    .label(t(Msg::OnDesktop))
                    .text_size(14)
                    .on_toggle(move |on| Message::Desktop(name.clone(), on)),
            );
        }
        if m.shows_on(Place::Screensaver) {
            let name = r.name.clone();
            places = places.push(
                toggler(config.screensaver.animation.name() == r.name)
                    .label(t(Msg::OnScreensaver))
                    .text_size(14)
                    .on_toggle(move |on| Message::Screensaver(name.clone(), on)),
            );
        }
        let mut card = column![head, row![space().width(ICON_GAP), places]].spacing(8);
        // amber: a switch for each column, and a word on the viewer.
        let columns = crate::amber_page::columns_of(&r.name, m, lang);
        let amber_too = m.shows_on(Place::Amber);
        if !columns.is_empty() || ((m.preview || m.details) && amber_too) {
            let mut amber = column![].spacing(8);
            for c in columns {
                let key = c.key.clone();
                amber = amber.push(
                    toggler(config.amber.columns.contains(&c.key))
                        .label(t(Msg::AmberColumnOn).replace("{}", &c.title))
                        .text_size(14)
                        .on_toggle(move |on| Message::AmberColumn(key.clone(), on)),
                );
            }
            if m.preview && amber_too {
                amber = amber.push(text(t(Msg::AmberPreviewNote)).size(12).style(text::secondary));
            }
            if m.details && amber_too {
                amber = amber.push(text(t(Msg::AmberDetailsNote)).size(12).style(text::secondary));
            }
            card = card.push(row![space().width(ICON_GAP), amber]);
        }
        if self.expanded.contains(&r.name) {
            if r.name == remote_login::PLUGIN {
                let login = self.remote.view(lang).map(Message::Remote);
                card = card.push(row![space().width(ICON_GAP), login]);
            }
            card = card.push(row![space().width(ICON_GAP), self.settings_view(r, config, lang)]);
        }
        card.into()
    }

    fn settings_view<'a>(&'a self, r: &'a Row, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let own = config.plugins.get(&r.name).and_then(toml::Value::as_table);
        let mut form = column![].spacing(10);
        for s in &r.manifest.settings {
            let current = own
                .and_then(|t| t.get(&s.key))
                .filter(|v| jantar_config::plugin_manifest::fits(s, v))
                .or(s.default.as_ref());
            let (name, key) = (r.name.clone(), s.key.clone());
            let label = if s.label.is_empty() {
                s.key.clone()
            } else {
                s.label.get(lang).to_owned()
            };
            let field: Element<'a, Message> = match s.kind {
                SettingKind::Bool => toggler(current.and_then(toml::Value::as_bool).unwrap_or(false))
                    .on_toggle(move |b| Message::Bool(name.clone(), key.clone(), b))
                    .into(),
                SettingKind::Choice => {
                    let choices: Vec<Option_> = s
                        .choices
                        .iter()
                        .map(|c| Option_ {
                            label: if c.label.is_empty() {
                                c.value.clone()
                            } else {
                                c.label.get(lang).to_owned()
                            },
                            value: c.value.clone(),
                        })
                        .collect();
                    let now = current
                        .and_then(toml::Value::as_str)
                        .and_then(|v| choices.iter().find(|c| c.value == v).cloned());
                    pick_list(choices, now, move |c| {
                        Message::Choose(name.clone(), key.clone(), c)
                    })
                    .width(Length::Fixed(220.0))
                    .into()
                }
                SettingKind::String | SettingKind::Int | SettingKind::Float => {
                    let shown = match self.drafts.get(&(r.name.clone(), s.key.clone())) {
                        Some(d) => d.clone(),
                        None => match current {
                            Some(toml::Value::String(v)) => v.clone(),
                            Some(v) => v.to_string(),
                            None => String::new(),
                        },
                    };
                    let bad = self
                        .drafts
                        .get(&(r.name.clone(), s.key.clone()))
                        .is_some_and(|d| parse(s, d).is_none());
                    let mut input = text_input("", &shown)
                        .on_input(move |v| Message::Text(name.clone(), key.clone(), v))
                        .width(Length::Fixed(220.0));
                    if bad {
                        input = input.style(|theme, status| {
                            let mut style = text_input::default(theme, status);
                            style.border.color = theme.palette().danger;
                            style
                        });
                    }
                    input.into()
                }
            };
            let mut words = column![text(label)].spacing(2);
            let mut help = s.help.get(lang).to_owned();
            if let (Some(lo), Some(hi)) = (s.min, s.max) {
                help = format!("{help} ({lo}–{hi})").trim().to_owned();
            }
            if !help.is_empty() {
                words = words.push(text(help).size(12).style(text::secondary));
            }
            form = form.push(
                row![container(words).width(Length::Fill), field]
                    .spacing(12)
                    .align_y(iced::Center),
            );
        }
        form = form.push(
            button(text(tr(lang, Msg::PluginDefaults)).size(12))
                .style(button::text)
                .on_press(Message::Defaults(r.name.clone())),
        );
        container(form).width(Length::Fill).into()
    }

    fn catalog_view<'a>(&'a self, loaded: &'a Loaded, config: &Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let index = match &self.catalog {
            CatalogState::Idle | CatalogState::Loading => {
                return text(t(Msg::CatalogLoading)).style(text::secondary).into();
            }
            CatalogState::Failed(e) => {
                return column![
                    text(t(Msg::CatalogFailed)).style(text::danger),
                    text(e.clone()).size(12).style(text::secondary),
                ]
                .spacing(4)
                .into();
            }
            CatalogState::Ready(index) => index,
        };
        let have: HashSet<&str> = loaded.rows.iter().map(|r| r.name.as_str()).collect();
        let mut list = column![].spacing(16);
        let mut any = false;
        for &section in self.filter.sections() {
            let items = index
                .plugins
                .iter()
                .filter(|e| !have.contains(e.name.as_str()))
                .filter(|e| section.passes(e.places.iter().map(String::as_str)))
                .map(|e| {
                    let title = match catalog::text(&e.title, lang.code()) {
                        "" => e.name.clone(),
                        s => s.to_owned(),
                    };
                    (
                        Category::from_name(&e.category),
                        title,
                        self.entry_view(e, config, lang),
                    )
                })
                .collect();
            if let Some(group) = grouped(items, lang) {
                any = true;
                if let Some(h) = section_heading(section, self.filter, lang) {
                    list = list.push(h);
                }
                list = list.push(group);
            }
        }
        if !any {
            let m = if self.filter == Filter::All {
                Msg::CatalogAllInstalled
            } else {
                Msg::CatalogNoneOfKind
            };
            return text(t(m)).style(text::secondary).into();
        }
        list.into()
    }

    fn entry_view<'a>(&'a self, e: &'a Entry, config: &Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let code = lang.code();
        let title = match catalog::text(&e.title, code) {
            "" => e.name.as_str(),
            s => s,
        };
        let mut about = vec![e.name.clone(), e.version.clone()];
        if !e.author.is_empty() {
            about.push(e.author.clone());
        }
        let places: Vec<&str> = e
            .places
            .iter()
            .filter_map(|p| match p.as_str() {
                "panel" => Some(t(Msg::OnPanel)),
                "desktop" => Some(t(Msg::OnDesktop)),
                "amber" => Some(t(Msg::InAmber)),
                _ => None,
            })
            .collect();
        if !places.is_empty() {
            about.push(places.join(", ").to_lowercase());
        }
        let mut words = column![
            text(title),
            text(about.join(" · ")).size(12).style(text::secondary)
        ]
        .spacing(2);
        let description = catalog::text(&e.description, code);
        if !description.is_empty() {
            words = words.push(text(description).size(12));
        }
        if !e.requires.is_empty() {
            let missing = e.missing();
            let mut line = format!("{} {}", t(Msg::Requires), e.requires.join(", "));
            if !missing.is_empty() {
                line = format!("{line} — {}: {}", t(Msg::MissingPrograms), missing.join(", "));
            }
            let style = if missing.is_empty() {
                text::secondary
            } else {
                text::danger
            };
            words = words.push(text(line).size(12).style(style));
        }
        let busy = self.busy.contains(&e.name);
        let label = if busy { t(Msg::Installing) } else { t(Msg::Install) };
        row![
            icon_view(
                e.icon
                    .as_ref()
                    .and_then(|i| self.catalog_icons.get(i))
                    .cloned()
                    .flatten(),
                is_dark(config),
            ),
            container(words).width(Length::Fill),
            button(text(label).size(12)).on_press_maybe((!busy).then(|| Message::Install(e.name.clone()))),
        ]
        .spacing(12)
        .align_y(iced::alignment::Vertical::Top)
        .into()
    }
}

/// Icon size on the page (as on the Autostart page) plus the gap after it.
const ICON: f32 = 28.0;
const ICON_GAP: f32 = ICON + 12.0;

fn icon_view<'a>(icon: Option<PluginIcon>, dark: bool) -> Element<'a, Message> {
    match icon {
        Some(i) => {
            let h = if dark { i.on_dark } else { i.on_light };
            image(h).width(ICON).height(ICON).into()
        }
        None => space().width(ICON).height(ICON).into(),
    }
}

/// A plugin's icon for both kinds of themes: they change while the page is open, and a
/// one-color icon has to show on each.
#[derive(Debug, Clone)]
pub struct PluginIcon {
    on_light: image::Handle,
    on_dark: image::Handle,
}

fn plugin_icon(icons: &mut Icons, name: &str) -> Option<PluginIcon> {
    const DARK: [u8; 3] = [0x2e, 0x34, 0x36];
    const LIGHT: [u8; 3] = [0xe6, 0xe6, 0xe6];
    let mut on = |ink, paper| {
        icons
            .plugin_icon(name, ICON as u32 * 2, 2, ink, paper)
            .map(|p| handle(&p))
    };
    match (on(DARK, LIGHT), on(LIGHT, DARK)) {
        (Some(on_light), Some(on_dark)) => Some(PluginIcon { on_light, on_dark }),
        // The icon of any program.
        _ => render_icon(icons, name).map(|h| PluginIcon {
            on_light: h.clone(),
            on_dark: h,
        }),
    }
}

/// Whether the desktop's colors are light text on dark.
fn is_dark(config: &Config) -> bool {
    let sum = |c: jantar_config::Color| u32::from(c.r) + u32::from(c.g) + u32::from(c.b);
    sum(config.theme.background) < sum(config.theme.foreground)
}

fn heading(s: &str) -> Element<'_, Message> {
    text(s).size(16).into()
}

/// A text typed in a setting's field, as the value to write (None: not valid yet).
fn parse(s: &Setting, text: &str) -> Option<Value> {
    let in_range = |x: f64| s.min.is_none_or(|lo| x >= lo) && s.max.is_none_or(|hi| x <= hi);
    match s.kind {
        SettingKind::String => Some(Value::Str(text.to_owned())),
        SettingKind::Int => {
            let n: i64 = text.trim().parse().ok()?;
            in_range(n as f64).then_some(Value::Int(n))
        }
        SettingKind::Float => {
            let x: f64 = text.trim().replace(',', ".").parse().ok()?;
            (x.is_finite() && in_range(x)).then_some(Value::Float(x))
        }
        SettingKind::Bool | SettingKind::Choice => None,
    }
}

/// Past the right edge of any monitor: the shell moves such a tile to the edge.
const RIGHT_EDGE: i32 = 10_000;

/// A tile for `plugin` where no other one is: first in a column at the right edge of the
/// monitor (the desktop icons are on the left), then in rows of three in the middle. The
/// shell keeps it inside the free area of the monitor; it can be dragged from there.
fn new_tile(tiles: &[Tile], plugin: String, id: Option<String>) -> Tile {
    let (w, h) = TileSize::Medium.size();
    let (w, h) = (w as i32 + 16, h as i32 + 16);
    let right = (0..4).map(|k| (RIGHT_EDGE, 16 + k * h));
    let middle = (0..).map(|n| (320 + (n % 3) * w, 16 + (n / 3) * h));
    let (x, y) = right
        .chain(middle)
        .find(|&(x, y)| !tiles.iter().any(|t| (t.x - x).abs() < w && (t.y - y).abs() < h))
        .unwrap_or((RIGHT_EDGE, 16));
    Tile {
        plugin,
        id,
        output: None,
        x,
        y,
        size: TileSize::Medium,
    }
}

fn load() -> Loaded {
    let mut loaded = Loaded::default();
    refresh(&mut loaded);
    loaded
}

/// Read the installed plugins again, rendering icons not seen yet.
fn refresh(loaded: &mut Loaded) {
    loaded.rows = catalog::installed()
        .into_iter()
        .map(|p| {
            let (manifest, broken) = match jantar_xdg::dirs::plugin_manifest(&p.path) {
                None => (Manifest::default(), None),
                Some(file) => match std::fs::read_to_string(&file)
                    .map_err(|e| e.to_string())
                    .and_then(|s| Manifest::parse(&s))
                {
                    Ok(m) => (m, None),
                    Err(e) => (Manifest::default(), Some(e)),
                },
            };
            Row {
                name: p.name,
                origin: p.origin,
                manifest,
                broken,
            }
        })
        .collect();
    let mut theme: Option<Icons> = None;
    for r in &loaded.rows {
        let Some(name) = &r.manifest.icon else { continue };
        if loaded.icons.contains_key(name) {
            continue;
        }
        let icons = theme.get_or_insert_with(Icons::new);
        let icon = plugin_icon(icons, name);
        loaded.icons.insert(name.clone(), icon);
    }
}

/// Ask the running shell to look at the plugins again (nothing happens without one).
pub(crate) fn tell_shell() {
    let Some(path) = jantar_config::runtime_file("jantar", "sock") else {
        return;
    };
    if let Ok(mut s) = std::os::unix::net::UnixStream::connect(path) {
        let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let _ = s.write_all(b"plugins\n");
    }
}

/// Open a file or folder in the user's program for it.
fn open(path: &Path) {
    if let Err(e) = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .spawn()
    {
        eprintln!("jantar-settings: xdg-open {}: {e}", path.display());
    }
}

const TEMPLATE_LUA: &str = r#"-- My plugin: shows a text on the panel or on a tile on the desktop.
-- How to write plugins: https://github.com/spidero/jantar/blob/main/docs/plugins.md
local p = {}
local text = "Hello"

function p.init(cfg)
  text = cfg.text or text
end

function p.view(place)
  if place == "desktop" then
    return { text = text }
  end
  return text
end

return p
"#;

const TEMPLATE_TOML: &str = r#"version = "0.1.0"
title = "@NAME@"
description = "My own plugin."
places = ["panel", "desktop"]
category = "other"

[[settings]]
key = "text"
type = "string"
default = "Hello"
label = { en = "Text", pl = "Tekst" }
"#;

/// Make a new plugin from the template in the user's directory; returns its script.
fn new_plugin() -> Result<PathBuf, String> {
    let root = catalog::user_dir().ok_or("no home directory")?;
    let name = (1..100)
        .map(|n| {
            if n == 1 {
                "my-plugin".to_owned()
            } else {
                format!("my-plugin-{n}")
            }
        })
        .find(|n| jantar_xdg::dirs::find_plugin(n).is_none() && !root.join(n).exists())
        .ok_or("too many new plugins")?;
    let dir = root.join(&name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let script = dir.join("plugin.lua");
    std::fs::write(dir.join("plugin.toml"), TEMPLATE_TOML.replace("@NAME@", &name))
        .and_then(|()| std::fs::write(&script, TEMPLATE_LUA))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(kind: &str, extra: &str) -> Setting {
        let text = format!("[[settings]]\nkey = \"k\"\ntype = \"{kind}\"\n{extra}\n");
        Manifest::parse(&text).expect("manifest").settings.remove(0)
    }

    #[test]
    fn typed_values_are_checked() {
        let int = setting("int", "min = 1\nmax = 60");
        assert!(matches!(parse(&int, " 5 "), Some(Value::Int(5))));
        assert!(parse(&int, "0").is_none());
        assert!(parse(&int, "5x").is_none());
        let float = setting("float", "");
        assert!(matches!(parse(&float, "1,5"), Some(Value::Float(x)) if x == 1.5));
        assert!(matches!(parse(&setting("string", ""), ""), Some(Value::Str(s)) if s.is_empty()));
    }

    #[test]
    fn new_tiles_do_not_cover_others() {
        let mut tiles = Vec::new();
        for n in 0..6 {
            let t = new_tile(&tiles, format!("p{n}"), None);
            assert!(!tiles.iter().any(|o: &Tile| (o.x, o.y) == (t.x, t.y)));
            tiles.push(t);
        }
        assert_eq!((tiles[3].x, tiles[3].y), (RIGHT_EDGE, 16 + 3 * 156));
        assert_eq!((tiles[4].x, tiles[4].y), (320, 16));
    }

    #[test]
    fn the_template_is_a_valid_plugin() {
        let m = Manifest::parse(&TEMPLATE_TOML.replace("@NAME@", "my-plugin")).expect("template");
        assert!(m.shows_on(Place::Desktop) && m.shows_on(Place::Panel));
        assert!(jantar_config::plugin_manifest::fits(
            &m.settings[0],
            &toml::Value::String("x".into())
        ));
    }
}
