//! The "Amber" page: the file manager (`[amber]`). Amber follows the file while it is
//! open, so every change shows at once.

use std::fmt;

use iced::widget::{button, checkbox, column, pick_list, row, rule, text, text_input};
use iced::{Element, Length};
use jantar_config::{AmberSort, AmberView, Config, Lang};

use crate::panel_page::Write;
use crate::tr::{Msg, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortChoice {
    pub sort: AmberSort,
    lang: Lang,
}

impl fmt::Display for SortChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = match self.sort {
            AmberSort::Name => Msg::AmberSortName,
            AmberSort::Ext => Msg::AmberSortExt,
            AmberSort::Size => Msg::AmberSortSize,
            AmberSort::Date => Msg::AmberSortDate,
        };
        f.write_str(tr(self.lang, m))
    }
}

/// The panels as a list or as icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewChoice {
    pub view: AmberView,
    lang: Lang,
}

impl fmt::Display for ViewChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = match self.view {
            AmberView::List => Msg::AmberViewList,
            AmberView::Icons => Msg::AmberViewIcons,
        };
        f.write_str(tr(self.lang, m))
    }
}

/// A text size; 0 follows the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontChoice {
    pub size: u32,
    /// The theme's size, shown with the "as in the theme" entry.
    theme: u32,
    lang: Lang,
}

impl fmt::Display for FontChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.size {
            0 => write!(f, "{} ({})", tr(self.lang, Msg::AmberFontTheme), self.theme),
            n => write!(f, "{n}"),
        }
    }
}

const ICON_SIZES: [u32; 6] = [48, 64, 96, 128, 192, 256];
const SIZES: [u32; 12] = [10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28];

#[derive(Debug, Clone)]
pub enum Message {
    Single(bool),
    Hidden(bool),
    Sort(SortChoice),
    Reverse(bool),
    Font(FontChoice),
    ConfirmTrash(bool),
    ConfirmQuit(bool),
    Remember(bool),
    Sidebar(bool),
    View(ViewChoice),
    IconSize(u32),
    Thumbnails(bool),
    SevenZip(String),
    Unrar(String),
    Rar(String),
    /// A plugin's column (`"<plugin>.<column>"`) shown or hidden.
    Column(String, bool),
    /// The Size and Modified columns shown or hidden.
    SizeColumn(bool),
    DateColumn(bool),
    /// Every column back to its usual width (`[amber] widths` removed).
    ResetWidths,
    /// Forget a server connected to lately (`[amber] servers`).
    Forget(String),
    /// Show the default applications page (handled by the window).
    Defaults,
}

/// A column an installed plugin adds to amber's panels.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginColumn {
    /// `"<plugin>.<column>"`, as `[amber] columns` names it.
    pub key: String,
    pub title: String,
    /// The plugin's name for people.
    pub plugin: String,
}

/// The columns `manifest` (of plugin `name`) adds, in `lang`.
pub fn columns_of(
    name: &str,
    manifest: &jantar_config::plugin_manifest::Manifest,
    lang: Lang,
) -> Vec<PluginColumn> {
    use jantar_config::plugin_manifest::Place;
    if !manifest.shows_on(Place::Amber) {
        return Vec::new();
    }
    let plugin = match manifest.title.get(lang) {
        "" => name.to_owned(),
        t => t.to_owned(),
    };
    manifest
        .columns
        .iter()
        .map(|c| PluginColumn {
            key: format!("{name}.{}", c.id),
            title: match c.title.get(lang) {
                "" => c.id.clone(),
                t => t.to_owned(),
            },
            plugin: plugin.clone(),
        })
        .collect()
}

/// `[amber] columns` with `key` shown or hidden; the others keep their order.
pub fn toggled(columns: &[String], key: &str, on: bool) -> Vec<String> {
    let mut out: Vec<String> = columns.iter().filter(|k| *k != key).cloned().collect();
    if on {
        out.push(key.to_owned());
    }
    out
}

#[derive(Default)]
pub struct AmberPage {
    /// The installed plugins' columns, read when the page is shown.
    columns: Vec<PluginColumn>,
}

impl AmberPage {
    /// Read the installed plugins' columns (when the page is shown).
    pub fn load_plugins(&mut self, lang: Lang) {
        use jantar_config::plugin_manifest::Manifest;
        self.columns = jantar_xdg::catalog::installed()
            .into_iter()
            .filter_map(|p| {
                let file = jantar_xdg::dirs::plugin_manifest(&p.path)?;
                let m = Manifest::parse(&std::fs::read_to_string(file).ok()?).ok()?;
                Some(columns_of(&p.name, &m, lang))
            })
            .flatten()
            .collect();
    }

    /// The write a message makes, if any.
    pub fn update(&mut self, message: Message, config: &Config) -> Option<Write> {
        Some(match message {
            Message::Single(on) => Write::Bool(&["amber", "single"], on),
            Message::Hidden(on) => Write::Bool(&["amber", "hidden"], on),
            Message::Sort(c) => Write::Str(&["amber", "sort"], c.sort.name().into()),
            Message::Reverse(on) => Write::Bool(&["amber", "sort_reverse"], on),
            Message::Font(c) => Write::Int(&["amber", "font_size"], i64::from(c.size)),
            Message::ConfirmTrash(on) => Write::Bool(&["amber", "confirm_trash"], on),
            Message::ConfirmQuit(on) => Write::Bool(&["amber", "confirm_quit"], on),
            Message::Remember(on) => Write::Bool(&["amber", "remember"], on),
            Message::Sidebar(on) => Write::Bool(&["amber", "sidebar"], on),
            Message::View(c) => Write::Str(
                &["amber", "view"],
                match c.view {
                    AmberView::List => "list".into(),
                    AmberView::Icons => "icons".into(),
                },
            ),
            Message::IconSize(px) => Write::Int(&["amber", "icon_size"], i64::from(px)),
            Message::Thumbnails(on) => Write::Bool(&["amber", "thumbnails"], on),
            Message::SevenZip(v) => Write::Str(&["amber", "archivers", "sevenzip"], v),
            Message::Unrar(v) => Write::Str(&["amber", "archivers", "unrar"], v),
            Message::Rar(v) => Write::Str(&["amber", "archivers", "rar"], v),
            Message::SizeColumn(on) => Write::Bool(&["amber", "size_column"], on),
            Message::DateColumn(on) => Write::Bool(&["amber", "date_column"], on),
            Message::ResetWidths => Write::Remove(&["amber", "widths"]),
            Message::Column(key, on) => {
                Write::List(&["amber", "columns"], toggled(&config.amber.columns, &key, on))
            }
            Message::Forget(address) => Write::List(
                &["amber", "servers"],
                config
                    .amber
                    .servers
                    .iter()
                    .filter(|a| **a != address)
                    .cloned()
                    .collect(),
            ),
            Message::Defaults => return None,
        })
    }

    pub fn view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        let a = &config.amber;
        let labeled = |label: &'a str, content: Element<'a, Message>| -> Element<'a, Message> {
            row![text(label).width(170), content]
                .spacing(12)
                .align_y(iced::Center)
                .into()
        };
        let sorts: Vec<SortChoice> = AmberSort::ALL
            .iter()
            .map(|&sort| SortChoice { sort, lang })
            .collect();
        let theme = config.theme.font_size.get();
        let font = |size| FontChoice { size, theme, lang };
        let mut fonts: Vec<FontChoice> = std::iter::once(0).chain(SIZES).map(font).collect();
        let size = a.font_size.get();
        // A size from the file that is not in the list still shows as chosen.
        if !fonts.iter().any(|c| c.size == size) {
            fonts.push(font(size));
        }
        let views = [AmberView::List, AmberView::Icons].map(|view| ViewChoice { view, lang });
        let mut icon_sizes = ICON_SIZES.to_vec();
        let icon_size = a.icon_size.get();
        if !icon_sizes.contains(&icon_size) {
            icon_sizes.push(icon_size);
        }
        let arc = &a.archivers;
        let found = |path: Option<std::path::PathBuf>| -> Element<'a, Message> {
            match path {
                Some(p) => text(t(Msg::AmberFound).replace("{}", &p.display().to_string()))
                    .size(12)
                    .style(text::success)
                    .into(),
                None => text(t(Msg::AmberNotFound)).size(12).style(text::danger).into(),
            }
        };
        let seven = arc.sevenzip_path();
        let unrar = arc.unrar_path();
        // Without unrar, RAR still opens through 7-Zip.
        let unrar_status = if unrar.is_none() && seven.is_some() {
            text(t(Msg::AmberRarBy7z)).size(12).style(text::secondary).into()
        } else {
            found(unrar)
        };
        let program = |label, value: &'a str, hint, on: fn(String) -> Message, status| {
            labeled(
                label,
                row![text_input(hint, value).on_input(on).width(220), status,]
                    .spacing(12)
                    .align_y(iced::Center)
                    .into(),
            )
        };
        let cmd = |s: &'a str| text(s).size(13).font(iced::Font::MONOSPACE);
        column![
            text(t(Msg::AmberTitle)).size(22),
            rule::horizontal(1),
            checkbox(a.single)
                .label(t(Msg::AmberSingle))
                .on_toggle(Message::Single),
            checkbox(a.hidden)
                .label(t(Msg::AmberHidden))
                .on_toggle(Message::Hidden),
            labeled(
                t(Msg::AmberSort),
                row![
                    pick_list(sorts, Some(SortChoice { sort: a.sort, lang }), Message::Sort),
                    checkbox(a.sort_reverse)
                        .label(t(Msg::AmberSortReverse))
                        .on_toggle(Message::Reverse),
                ]
                .spacing(16)
                .align_y(iced::Center)
                .into(),
            ),
            labeled(
                t(Msg::AmberFont),
                pick_list(fonts, Some(font(size)), Message::Font).into(),
            ),
            checkbox(a.confirm_trash)
                .label(t(Msg::AmberConfirmTrash))
                .on_toggle(Message::ConfirmTrash),
            checkbox(a.confirm_quit)
                .label(t(Msg::AmberConfirmQuit))
                .on_toggle(Message::ConfirmQuit),
            checkbox(a.remember)
                .label(t(Msg::AmberRemember))
                .on_toggle(Message::Remember),
            checkbox(a.sidebar)
                .label(t(Msg::AmberSidebar))
                .on_toggle(Message::Sidebar),
            labeled(
                t(Msg::AmberView),
                pick_list(views, Some(ViewChoice { view: a.view, lang }), Message::View).into(),
            ),
            labeled(
                t(Msg::AmberIconSize),
                pick_list(icon_sizes, Some(icon_size), Message::IconSize).into(),
            ),
            checkbox(a.thumbnails)
                .label(t(Msg::AmberThumbnails))
                .on_toggle(Message::Thumbnails),
            text(t(Msg::AmberKeysHelp)).size(12).style(text::secondary),
            rule::horizontal(1),
            text(t(Msg::AmberColumnsTitle)).size(18),
            checkbox(a.size_column)
                .label(t(Msg::AmberSizeColumn))
                .on_toggle(Message::SizeColumn),
            checkbox(a.date_column)
                .label(t(Msg::AmberDateColumn))
                .on_toggle(Message::DateColumn),
            text(t(Msg::AmberWidthsHelp)).size(12).style(text::secondary),
            button(text(t(Msg::AmberResetWidths)))
                .style(button::secondary)
                .on_press_maybe((!a.widths.is_empty()).then_some(Message::ResetWidths)),
            text(t(Msg::AmberColumns)).size(15),
            self.columns_view(config, lang),
            rule::horizontal(1),
            text(t(Msg::AmberDefaultsHelp)).size(12).style(text::secondary),
            button(text(t(Msg::AmberDefaultsButton))).on_press(Message::Defaults),
            rule::horizontal(1),
            text(t(Msg::AmberArchivers)).size(18),
            text(t(Msg::AmberArchiversHelp)).size(12).style(text::secondary),
            program(
                t(Msg::AmberSevenZip),
                &arc.sevenzip,
                "7z",
                Message::SevenZip,
                found(seven)
            ),
            program(
                t(Msg::AmberUnrar),
                &arc.unrar,
                "unrar",
                Message::Unrar,
                unrar_status
            ),
            program(
                t(Msg::AmberRar),
                &arc.rar,
                "rar",
                Message::Rar,
                found(arc.rar_path())
            ),
            text(t(Msg::AmberInstall)),
            column![
                cmd("Debian 13, Ubuntu 24.04+:  sudo apt install 7zip unrar rar"),
                cmd("Arch:                      sudo pacman -S 7zip unrar"),
            ]
            .spacing(4),
            text(t(Msg::AmberNonFree)).size(12).style(text::secondary),
            rule::horizontal(1),
            text(t(Msg::AmberServers)).size(18),
            servers_view(config, lang),
        ]
        .spacing(16)
        .width(Length::Fill)
        .into()
    }
}

/// The servers amber connected to lately, each with a button that forgets it.
fn servers_view<'a>(config: &'a Config, lang: Lang) -> Element<'a, Message> {
    let t = |m| tr(lang, m);
    let mut list = column![text(t(Msg::AmberServersHelp)).size(12).style(text::secondary)].spacing(10);
    if config.amber.servers.is_empty() {
        return list
            .push(text(t(Msg::AmberNoServers)).size(12).style(text::secondary))
            .into();
    }
    for address in &config.amber.servers {
        list = list.push(
            row![
                text(address.as_str()).width(Length::Fill),
                button(text(t(Msg::AmberForget))).on_press(Message::Forget(address.clone())),
            ]
            .spacing(12)
            .align_y(iced::Center),
        );
    }
    list.into()
}

impl AmberPage {
    fn columns_view<'a>(&self, config: &'a Config, lang: Lang) -> Element<'a, Message> {
        let t = |m| tr(lang, m);
        if self.columns.is_empty() {
            return text(t(Msg::AmberNoColumns))
                .size(12)
                .style(text::secondary)
                .into();
        }
        let mut list = column![text(t(Msg::AmberColumnsHelp)).size(12).style(text::secondary)].spacing(10);
        for c in &self.columns {
            let key = c.key.clone();
            list = list.push(
                checkbox(config.amber.columns.contains(&c.key))
                    .label(format!("{} — {}", c.title, c.plugin))
                    .on_toggle(move |on| Message::Column(key.clone(), on)),
            );
        }
        list.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_keep_their_order() {
        let now = vec!["a.x".to_owned(), "b.y".to_owned()];
        assert_eq!(toggled(&now, "c.z", true), ["a.x", "b.y", "c.z"]);
        assert_eq!(toggled(&now, "a.x", false), ["b.y"]);
        assert_eq!(
            toggled(&now, "a.x", true),
            ["b.y", "a.x"],
            "shown again: at the end"
        );
    }

    #[test]
    fn only_amber_plugins_add_columns() {
        use jantar_config::plugin_manifest::Manifest;
        let m = Manifest::parse(
            "title = { en = \"Images\" }\nplaces = [\"amber\"]\n[[columns]]\nid = \"size\"\ntitle = { en = \"Size\" }\n[[columns]]\nid = \"raw\"",
        )
        .expect("manifest");
        assert_eq!(
            columns_of("img", &m, Lang::En),
            vec![
                PluginColumn {
                    key: "img.size".into(),
                    title: "Size".into(),
                    plugin: "Images".into()
                },
                PluginColumn {
                    key: "img.raw".into(),
                    title: "raw".into(),
                    plugin: "Images".into()
                },
            ]
        );
        let panel = Manifest::parse("[[columns]]\nid = \"size\"").expect("manifest");
        assert!(
            columns_of("p", &panel, Lang::En).is_empty(),
            "not for amber: no columns"
        );
    }
}
