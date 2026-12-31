//! The "Autostart" page: programs started at login (XDG autostart, run by
//! `jantar-shell autostart`). Each can be turned on or off, installed applications
//! added, and the user's own entries removed.
//!
//! These settings are not in `jantar.toml`: they are the freedesktop autostart files in
//! `~/.config/autostart`, which other desktops and tools read and write too.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, image, pick_list, row, rule, space, text, toggler};
use iced::{Element, Length, Task};
use jantar_config::Lang;
use jantar_xdg::autostart::{self, Skip};
use jantar_xdg::entry::DesktopEntry;
use jantar_xdg::icons::Icons;

use crate::tr::{Msg, tr};

/// Icon size on the page, in logical pixels; rendered at twice that for HiDPI.
const ICON: u32 = 28;

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Loaded),
    Toggle(String, bool),
    Remove(String),
    Add(Choice),
}

/// What the page shows, read in the background when it opens.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    rows: Vec<Row>,
    apps: Vec<Choice>,
    icons: HashMap<String, Option<image::Handle>>,
}

#[derive(Debug, Clone)]
struct Row {
    id: String,
    name: String,
    comment: String,
    icon: String,
    on: bool,
    /// Why it would not start even when on (only `Replaced` is listed).
    blocked: Option<Skip>,
    /// The system file with this name, if any; without one the entry is the user's own.
    system: Option<PathBuf>,
}

/// An installed application that can be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    id: String,
    name: String,
    file: PathBuf,
}

impl fmt::Display for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Default)]
pub struct AutostartPage {
    loaded: Option<Loaded>,
    loading: bool,
    error: Option<String>,
}

impl AutostartPage {
    /// Read the entries when the page is first shown (later visits refresh them).
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        if self.loading {
            return Task::none();
        }
        if let Some(loaded) = self.loaded.as_mut() {
            refresh(loaded);
            return Task::none();
        }
        self.loading = true;
        Task::perform(async { load() }, Message::Loaded)
    }

    pub fn update(&mut self, message: Message) {
        if let Message::Loaded(loaded) = message {
            self.loading = false;
            self.loaded = Some(loaded);
            return;
        }
        let Some(user_dir) = autostart::dirs().into_iter().next() else {
            return;
        };
        let result = match message {
            Message::Loaded(_) => return,
            Message::Toggle(id, on) => {
                let system = self.row(&id).and_then(|r| r.system.clone());
                autostart::set_enabled(&user_dir, system.as_deref(), &id, on)
            }
            Message::Remove(id) => std::fs::remove_file(user_dir.join(&id)),
            Message::Add(choice) => autostart::add(&user_dir, &choice.file, &choice.id),
        };
        self.error = result.err().map(|e| format!("{}: {e}", user_dir.display()));
        if let Some(loaded) = self.loaded.as_mut() {
            refresh(loaded);
        }
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.loaded.as_ref()?.rows.iter().find(|r| r.id == id)
    }

    pub fn view(&self, lang: Lang) -> Element<'_, Message> {
        let t = |m| tr(lang, m);
        let mut page = column![
            text(t(Msg::Autostart)).size(22),
            rule::horizontal(1),
            text(t(Msg::AutostartHelp)).size(12).style(text::secondary),
        ]
        .spacing(16);
        let Some(loaded) = &self.loaded else {
            return page.push(text(t(Msg::Loading))).into();
        };
        if loaded.rows.is_empty() {
            page = page.push(text(t(Msg::AutostartEmpty)).style(text::secondary));
        }
        let mut list = column![].spacing(10);
        for r in &loaded.rows {
            list = list.push(row_view(r, loaded.icons.get(&r.icon).cloned().flatten(), lang));
        }
        page = page.push(list);
        let listed: Vec<&str> = loaded.rows.iter().map(|r| r.id.as_str()).collect();
        let addable: Vec<Choice> = loaded
            .apps
            .iter()
            .filter(|c| !listed.contains(&c.id.as_str()))
            .cloned()
            .collect();
        page = page.push(
            pick_list(addable, None::<Choice>, Message::Add)
                .placeholder(t(Msg::AutostartAdd))
                .width(Length::Fixed(280.0)),
        );
        if let Some(e) = &self.error {
            page = page.push(text(e.clone()).style(text::danger));
        }
        page.into()
    }
}

fn row_view(r: &Row, icon: Option<image::Handle>, lang: Lang) -> Element<'_, Message> {
    let t = |m| tr(lang, m);
    let icon: Element<'_, Message> = match icon {
        Some(h) => image(h).width(ICON as f32).height(ICON as f32).into(),
        None => space().width(ICON as f32).height(ICON as f32).into(),
    };
    let mut words = column![text(&r.name)].spacing(2);
    let note = match r.blocked {
        Some(Skip::Replaced) => t(Msg::AutostartReplaced),
        _ => r.comment.as_str(),
    };
    if !note.is_empty() {
        words = words.push(text(note).size(12).style(text::secondary));
    }
    let id = r.id.clone();
    let switch = toggler(r.on && r.blocked.is_none()).on_toggle_maybe(
        r.blocked
            .is_none()
            .then_some(move |on| Message::Toggle(id.clone(), on)),
    );
    let mut line = row![icon, container(words).width(Length::Fill)]
        .spacing(12)
        .align_y(iced::Center);
    if r.system.is_none() {
        line = line.push(
            button(text(t(Msg::Remove)).size(12))
                .style(button::text)
                .on_press(Message::Remove(r.id.clone())),
        );
    }
    line.push(switch).into()
}

/// Locale for names in desktop files, as gettext picks it.
fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_default()
}

fn load() -> Loaded {
    let lang = locale();
    let mut loaded = Loaded::default();
    refresh(&mut loaded);
    loaded.apps = jantar_xdg::apps::scan(&lang)
        .into_iter()
        .filter(|a| !a.entry.hidden)
        .map(|a| Choice {
            name: a.entry.name.clone(),
            id: a.id,
            file: a.file,
        })
        .collect();
    loaded
}

/// Read the autostart entries again, rendering icons not seen yet.
fn refresh(loaded: &mut Loaded) {
    let lang = locale();
    let dirs = autostart::dirs();
    let desktops = jantar_xdg::apps::current_desktops();
    let desktops: Vec<&str> = desktops.iter().map(String::as_str).collect();
    let entries = autostart::scan(&dirs, &desktops, &jantar_xdg::apps::program_exists);
    let system_file = |id: &str| dirs.iter().skip(1).map(|d| d.join(id)).find(|p| p.is_file());
    let mut rows: Vec<Row> = entries
        .into_iter()
        .filter(|a| matches!(a.blocked, None | Some(Skip::Replaced)))
        .map(|a| {
            let system = system_file(&a.id);
            // A bare `Hidden=true` copy has no name: the system file has.
            let entry = [Some(a.file.as_path()), system.as_deref()]
                .into_iter()
                .flatten()
                .find_map(|f| DesktopEntry::load(f, &lang).filter(|e| !e.name.is_empty()));
            let (name, comment, icon) = match entry {
                Some(e) => (e.name, e.comment, e.icon),
                None => (display_id(&a.id), String::new(), String::new()),
            };
            Row {
                on: a.skip.is_none() || a.skip == Some(Skip::Replaced),
                id: a.id,
                name,
                comment,
                icon,
                blocked: a.blocked,
                system,
            }
        })
        .collect();
    rows.sort_by_key(|r| jantar_xdg::apps::fold(&r.name));
    let mut theme: Option<Icons> = None;
    for r in &rows {
        if loaded.icons.contains_key(&r.icon) {
            continue;
        }
        let icons = theme.get_or_insert_with(Icons::new);
        let handle = render_icon(icons, &r.icon);
        loaded.icons.insert(r.icon.clone(), handle);
    }
    loaded.rows = rows;
}

fn display_id(id: &str) -> String {
    id.strip_suffix(".desktop").unwrap_or(id).to_string()
}

pub(crate) fn render_icon(icons: &mut Icons, name: &str) -> Option<image::Handle> {
    let px = ICON * 2;
    let path: PathBuf = icons
        .lookup(name, ICON, 2)
        .or_else(|| icons.lookup("application-x-executable", ICON, 2))?;
    Some(handle(&jantar_xdg::icons::render(Path::new(&path), px)?))
}

pub(crate) fn handle(pixmap: &jantar_xdg::icons::Pixmap) -> image::Handle {
    // tiny-skia keeps premultiplied pixels; iced takes straight alpha.
    let pixels: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    image::Handle::from_rgba(pixmap.width(), pixmap.height(), pixels)
}
