//! The shortcuts: Total Commander's, unless `[amber.keys]` of `jantar.toml` gives a
//! command its own. Moving in a panel (arrows, Tab, Space…) and letters without Ctrl or
//! Alt (the quick search) are not shortcuts and cannot be taken.

use std::collections::{BTreeMap, HashMap};

use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};

use crate::menu::Cmd;
use crate::tr::Msg;

/// A key with its modifiers, as compared: letters small, the number pad's Enter and
/// arrows the same as the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Keysym,
}

/// The keys with names, as they are in `jantar.toml`.
const NAMED: [(&str, Keysym); 30] = [
    ("F1", Keysym::F1),
    ("F2", Keysym::F2),
    ("F3", Keysym::F3),
    ("F4", Keysym::F4),
    ("F5", Keysym::F5),
    ("F6", Keysym::F6),
    ("F7", Keysym::F7),
    ("F8", Keysym::F8),
    ("F9", Keysym::F9),
    ("F10", Keysym::F10),
    ("F11", Keysym::F11),
    ("F12", Keysym::F12),
    ("Enter", Keysym::Return),
    ("Esc", Keysym::Escape),
    ("Tab", Keysym::Tab),
    ("Space", Keysym::space),
    ("Backspace", Keysym::BackSpace),
    ("Insert", Keysym::Insert),
    ("Delete", Keysym::Delete),
    ("Home", Keysym::Home),
    ("End", Keysym::End),
    ("PageUp", Keysym::Page_Up),
    ("PageDown", Keysym::Page_Down),
    ("Left", Keysym::Left),
    ("Right", Keysym::Right),
    ("Up", Keysym::Up),
    ("Down", Keysym::Down),
    ("Num+", Keysym::KP_Add),
    ("Num-", Keysym::KP_Subtract),
    ("Num*", Keysym::KP_Multiply),
];

/// The context menu key, beside [`NAMED`] (it has no place of its own there).
const MENU_KEY: (&str, Keysym) = ("Menu", Keysym::Menu);

fn named() -> impl Iterator<Item = (&'static str, Keysym)> {
    NAMED.into_iter().chain([MENU_KEY])
}

impl Chord {
    pub fn new(key: Keysym, m: &Modifiers) -> Self {
        Self::with(key, m.ctrl, m.alt, m.shift)
    }

    fn with(key: Keysym, ctrl: bool, alt: bool, mut shift: bool) -> Self {
        let key = match key {
            Keysym::ISO_Left_Tab => Keysym::Tab,
            Keysym::KP_Enter => Keysym::Return,
            Keysym::KP_Insert => Keysym::Insert,
            Keysym::KP_Delete => Keysym::Delete,
            Keysym::KP_Home => Keysym::Home,
            Keysym::KP_End => Keysym::End,
            Keysym::KP_Page_Up => Keysym::Page_Up,
            Keysym::KP_Page_Down => Keysym::Page_Down,
            Keysym::KP_Left => Keysym::Left,
            Keysym::KP_Right => Keysym::Right,
            Keysym::KP_Up => Keysym::Up,
            Keysym::KP_Down => Keysym::Down,
            k => k,
        };
        let key = if named().any(|(_, k)| k == key) {
            key
        } else {
            match key.key_char().filter(|c| !c.is_control()) {
                Some(c) if c.is_alphabetic() => {
                    let mut low = c.to_lowercase();
                    low.next().map_or(key, Keysym::from_char)
                }
                // Shift is already in the character ("+" is Shift+"=").
                Some(_) => {
                    shift = false;
                    key
                }
                None => key,
            }
        };
        Self {
            ctrl,
            alt,
            shift,
            key,
        }
    }

    /// "Ctrl+Shift+F3", "Alt+a", "Num+".
    pub fn parse(text: &str) -> Option<Self> {
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        let mut rest = text.trim();
        loop {
            let on = [("ctrl+", &mut ctrl), ("alt+", &mut alt), ("shift+", &mut shift)]
                .into_iter()
                .find(|(name, _)| {
                    rest.len() > name.len()
                        && rest
                            .get(..name.len())
                            .is_some_and(|r| r.eq_ignore_ascii_case(name))
                });
            let Some((name, on)) = on else { break };
            *on = true;
            rest = &rest[name.len()..];
        }
        let key = match named().find(|(n, _)| n.eq_ignore_ascii_case(rest)) {
            Some((_, k)) => k,
            None => {
                let mut chars = rest.chars();
                let c = chars.next().filter(|c| !c.is_control() && !c.is_whitespace())?;
                if chars.next().is_some() {
                    return None;
                }
                Keysym::from_char(c)
            }
        };
        Some(Self::with(key, ctrl, alt, shift))
    }

    /// As [`Chord::parse`] reads it; `None` for a key without a name (Ctrl alone…).
    pub fn name(&self) -> Option<String> {
        let key = match named().find(|(_, k)| *k == self.key) {
            Some((n, _)) => n.to_string(),
            None => {
                let c = self
                    .key
                    .key_char()
                    .filter(|c| !c.is_control() && !c.is_whitespace())?;
                c.to_uppercase().collect()
            }
        };
        let on = |on, name| if on { name } else { "" };
        Some(format!(
            "{}{}{}{key}",
            on(self.ctrl, "Ctrl+"),
            on(self.alt, "Alt+"),
            on(self.shift, "Shift+")
        ))
    }

    /// As the menus show it.
    pub fn shown(&self) -> String {
        let name = self.name().unwrap_or_default();
        for (key, sign) in [
            ("Left", "←"),
            ("Right", "→"),
            ("Up", "↑"),
            ("Down", "↓"),
            ("Num+", "Num +"),
            ("Num-", "Num −"),
            ("Num*", "Num *"),
        ] {
            // Not "PageUp": the whole key only.
            if let Some(mods) = name.strip_suffix(key)
                && (mods.is_empty() || mods.ends_with('+'))
            {
                return format!("{mods}{sign}");
            }
        }
        name
    }

    /// Whether it moves in the panels or is typed there: never a command's.
    pub fn is_fixed(&self) -> bool {
        if self.ctrl || self.alt {
            return false;
        }
        match self.key {
            Keysym::Return | Keysym::Home | Keysym::End | Keysym::Insert | Keysym::Delete => {
                !self.shift && !matches!(self.key, Keysym::Insert | Keysym::Delete)
            }
            Keysym::Left
            | Keysym::Right
            | Keysym::Up
            | Keysym::Down
            | Keysym::Page_Up
            | Keysym::Page_Down
            | Keysym::Tab
            | Keysym::BackSpace
            | Keysym::space
            | Keysym::Escape => true,
            Keysym::KP_Add | Keysym::KP_Subtract | Keysym::KP_Multiply => false,
            k => k.key_char().is_some_and(|c| !c.is_control()),
        }
    }
}

/// A command that can have keys: its name in `[amber.keys]`, how it is called, and its
/// usual keys (separated by spaces, the first one shown in the menus).
pub struct Bound {
    pub cmd: Cmd,
    pub id: &'static str,
    pub msg: Msg,
    pub keys: &'static str,
}

const fn b(cmd: Cmd, id: &'static str, msg: Msg, keys: &'static str) -> Bound {
    Bound { cmd, id, msg, keys }
}

/// In the order "Change shortcuts…" lists them. Total Commander's keys come first; Alt+I,
/// Ctrl+R and such are for those the session keeps for itself, or from before.
pub const BOUND: &[Bound] = &[
    b(Cmd::Open, "open", Msg::Open, "Enter Ctrl+PageDown"),
    b(Cmd::OpenWith, "open_with", Msg::OpenWith, "Shift+Enter"),
    b(Cmd::View, "view", Msg::View, "F3"),
    b(Cmd::Edit, "edit", Msg::Edit, "F4"),
    b(Cmd::Copy, "copy", Msg::Copy, "F5"),
    b(Cmd::Move, "move", Msg::Move, "F6"),
    b(Cmd::Rename, "rename", Msg::Rename, "Shift+F6"),
    b(Cmd::MultiRename, "multi_rename", Msg::MultiRename, "Ctrl+M"),
    b(Cmd::NewFolder, "new_folder", Msg::NewFolder, "F7"),
    b(Cmd::NewFile, "new_file", Msg::NewFile, "Shift+F4"),
    b(Cmd::Trash, "trash", Msg::ToTrash, "F8 Delete"),
    b(Cmd::Pack, "pack", Msg::Pack, "Alt+F5"),
    b(Cmd::Unpack, "unpack", Msg::Unpack, "Alt+F9 Alt+F6"),
    b(Cmd::Split, "split", Msg::Split, ""),
    b(Cmd::Join, "join", Msg::Join, ""),
    b(Cmd::WriteImage, "write_image", Msg::WriteImage, ""),
    b(Cmd::Properties, "properties", Msg::Properties, "Alt+Enter"),
    b(Cmd::Perms, "permissions", Msg::ChangePerms, "Alt+A"),
    b(Cmd::Checksums, "checksums", Msg::Checksums, ""),
    b(Cmd::Quit, "quit", Msg::Quit, "Ctrl+Q Alt+F4"),
    b(Cmd::MarkToggle, "mark", Msg::MarkToggle, "Insert"),
    b(Cmd::MarkAll, "mark_all", Msg::MarkAll, "Ctrl+A Ctrl+Num+"),
    b(
        Cmd::UnmarkAll,
        "unmark_all",
        Msg::UnmarkAll,
        "Ctrl+Shift+A Ctrl+Num-",
    ),
    b(Cmd::InvertMarks, "invert_marks", Msg::InvertMarks, "Num*"),
    b(Cmd::MarkMask, "mark_mask", Msg::MarkMask, "Num+"),
    b(Cmd::UnmarkMask, "unmark_mask", Msg::UnmarkMask, "Num-"),
    b(Cmd::Compare, "compare_folders", Msg::Compare, "Shift+F2"),
    b(Cmd::CompareFiles, "compare_files", Msg::CompareFiles, ""),
    b(Cmd::ClipCopy, "clip_copy", Msg::ClipCopy, "Ctrl+C Ctrl+Insert"),
    b(Cmd::ClipCut, "clip_cut", Msg::ClipCut, "Ctrl+X"),
    b(Cmd::Paste, "paste", Msg::Paste, "Ctrl+V Shift+Insert"),
    b(Cmd::Goto, "goto", Msg::Goto, "Ctrl+G"),
    b(Cmd::Places, "places", Msg::Places, "Alt+F1"),
    b(Cmd::PlacesRight, "places_right", Msg::PlacesRight, "Alt+F2"),
    b(Cmd::Connect, "connect", Msg::Connect, "Ctrl+F Ctrl+N"),
    b(
        Cmd::Disconnect,
        "disconnect",
        Msg::DisconnectServer,
        "Ctrl+Shift+F",
    ),
    b(Cmd::Search, "search", Msg::Search, "Alt+F7"),
    b(Cmd::Sync, "sync", Msg::Sync, ""),
    b(Cmd::AllFiles, "all_files", Msg::AllFiles, "Ctrl+Shift+B"),
    b(Cmd::Duplicates, "duplicates", Msg::Duplicates, ""),
    b(Cmd::Terminal, "terminal", Msg::Terminal, "Alt+T"),
    b(Cmd::Favourites, "favourites", Msg::Favourites, "Ctrl+D"),
    b(Cmd::Back, "back", Msg::Back, "Alt+Left"),
    b(Cmd::Forward, "forward", Msg::Forward, "Alt+Right"),
    b(Cmd::Up, "up", Msg::FolderUp, "Ctrl+PageUp"),
    b(Cmd::Home, "home", Msg::HomeDir, "Alt+Home"),
    b(Cmd::Swap, "swap", Msg::Swap, "Ctrl+U"),
    b(Cmd::Reload, "reload", Msg::Reload, "F2 Ctrl+R"),
    b(Cmd::NewTab, "new_tab", Msg::NewTab, "Ctrl+T"),
    b(Cmd::CloseTab, "close_tab", Msg::CloseTab, "Ctrl+W"),
    b(Cmd::NextTab, "next_tab", Msg::NextTab, "Ctrl+Tab"),
    b(Cmd::PrevTab, "previous_tab", Msg::PrevTab, "Ctrl+Shift+Tab"),
    b(Cmd::SortName, "sort_name", Msg::SortName, "Ctrl+F3"),
    b(Cmd::SortExt, "sort_ext", Msg::SortExt, "Ctrl+F4"),
    b(Cmd::SortDate, "sort_date", Msg::SortDate, "Ctrl+F5"),
    b(Cmd::SortSize, "sort_size", Msg::SortSize, "Ctrl+F6"),
    b(
        Cmd::ListView,
        "list_view",
        Msg::ListView,
        "Alt+L Ctrl+F2 Ctrl+Shift+F2",
    ),
    b(Cmd::Icons, "icons", Msg::IconView, "Alt+I Ctrl+Shift+F1"),
    b(
        Cmd::FolderSizes,
        "folder_sizes",
        Msg::FolderSizes,
        "Alt+Shift+Enter Ctrl+L",
    ),
    b(Cmd::Filter, "filter", Msg::Filter, "Ctrl+S"),
    b(Cmd::Hidden, "hidden", Msg::HiddenFiles, "Ctrl+H"),
    b(Cmd::Panels, "panels", Msg::TwoPanels, "Ctrl+P"),
    b(Cmd::Columns, "columns", Msg::Columns, ""),
    b(Cmd::Sidebar, "sidebar", Msg::Sidebar, "Ctrl+B"),
    b(Cmd::QuickView, "quick_view", Msg::QuickView, "Ctrl+Shift+Q"),
    b(Cmd::Menu, "menu", Msg::Menu, "F10 F9"),
    b(
        Cmd::ContextMenu,
        "context_menu",
        Msg::ContextMenu,
        "Shift+F10 Menu",
    ),
    b(Cmd::Settings, "settings", Msg::Settings, ""),
    b(Cmd::Keys, "help", Msg::KeysHelp, "F1"),
];

/// The keys as they are now: the usual ones and those of `[amber.keys]`.
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    by_chord: HashMap<Chord, Cmd>,
    /// Each command's keys that do reach it, the first one shown.
    by_cmd: HashMap<Cmd, Vec<Chord>>,
}

/// What `text` (separated by spaces) names, wrong ones told in the log.
fn chords(id: &str, text: &str) -> Vec<Chord> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        match Chord::parse(word) {
            Some(c) if c.is_fixed() => {
                log::warn!("[amber.keys] {id}: {word} moves in the panels, it cannot be a shortcut");
            }
            Some(c) => out.push(c),
            None => log::warn!("[amber.keys] {id}: no such key: {word}"),
        }
    }
    out
}

impl Keymap {
    pub fn new(own: &BTreeMap<String, String>) -> Self {
        for id in own.keys() {
            if !BOUND.iter().any(|b| b.id == id) {
                log::warn!("[amber.keys]: no such command: {id}");
            }
        }
        let mut map = Self::default();
        // Enter opens, whatever the settings say.
        map.bind(
            Cmd::Open,
            Chord {
                ctrl: false,
                alt: false,
                shift: false,
                key: Keysym::Return,
            },
        );
        // Own keys first: they are taken from the commands that usually have them.
        for bound in BOUND {
            if let Some(text) = own.get(bound.id) {
                for c in chords(bound.id, text) {
                    map.bind(bound.cmd, c);
                }
            }
        }
        for bound in BOUND.iter().filter(|b| !own.contains_key(b.id)) {
            for c in bound.keys.split_whitespace().filter_map(Chord::parse) {
                map.bind(bound.cmd, c);
            }
        }
        map
    }

    fn bind(&mut self, cmd: Cmd, chord: Chord) {
        if let std::collections::hash_map::Entry::Vacant(free) = self.by_chord.entry(chord) {
            free.insert(cmd);
            self.by_cmd.entry(cmd).or_default().push(chord);
        }
    }

    pub fn cmd(&self, chord: Chord) -> Option<Cmd> {
        self.by_chord.get(&chord).copied()
    }

    /// The key of `cmd` as the menus show it ("" without one).
    pub fn shown(&self, cmd: Cmd) -> String {
        self.by_cmd
            .get(&cmd)
            .and_then(|c| c.first())
            .map(Chord::shown)
            .unwrap_or_default()
    }

    /// All the keys of `cmd`, for the list of shortcuts.
    pub fn all_shown(&self, cmd: Cmd) -> String {
        let keys: Vec<String> = self
            .by_cmd
            .get(&cmd)
            .into_iter()
            .flatten()
            .map(Chord::shown)
            .collect();
        keys.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn the_table_is_sound() {
        let mut ids = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for b in BOUND {
            assert!(ids.insert(b.id), "{} twice", b.id);
            for word in b.keys.split_whitespace() {
                let c = chord(word);
                assert!(keys.insert(c), "{word} twice");
                assert_eq!(c.name().as_deref(), Some(word), "names round-trip");
                assert!(!c.is_fixed() || (b.cmd == Cmd::Open && word == "Enter"), "{word}");
            }
        }
    }

    #[test]
    fn total_commanders_keys() {
        let map = Keymap::new(&BTreeMap::new());
        for (key, cmd) in [
            ("F2", Cmd::Reload),
            ("Shift+F6", Cmd::Rename),
            ("F10", Cmd::Menu),
            ("Ctrl+L", Cmd::FolderSizes),
            ("Ctrl+PageUp", Cmd::Up),
            ("Num*", Cmd::InvertMarks),
            ("Enter", Cmd::Open),
        ] {
            assert_eq!(map.cmd(chord(key)), Some(cmd), "{key}");
        }
        assert_eq!(map.shown(Cmd::MarkMask), "Num +");
        assert_eq!(map.shown(Cmd::Back), "Alt+←");
        assert_eq!(map.shown(Cmd::Up), "Ctrl+PageUp");
        assert_eq!(map.all_shown(Cmd::Reload), "F2, Ctrl+R");
        assert_eq!(map.shown(Cmd::Sync), "");
    }

    #[test]
    fn pressed_keys_are_the_same_as_written() {
        let m = |ctrl, alt, shift| Modifiers {
            ctrl,
            alt,
            shift,
            ..Default::default()
        };
        assert_eq!(
            Chord::new(Keysym::A, &m(true, false, true)),
            chord("Ctrl+Shift+a")
        );
        // Caps Lock gives a capital letter without Shift.
        assert_eq!(Chord::new(Keysym::R, &m(true, false, false)), chord("Ctrl+R"));
        assert_eq!(
            Chord::new(Keysym::ISO_Left_Tab, &m(true, false, true)),
            chord("Ctrl+Shift+Tab")
        );
        assert_eq!(
            Chord::new(Keysym::KP_Enter, &m(false, true, false)),
            chord("Alt+Enter")
        );
        assert_eq!(Chord::new(Keysym::plus, &m(true, false, true)), chord("Ctrl++"));
        assert_eq!(chord("ctrl+num+").name().as_deref(), Some("Ctrl+Num+"));
        assert_eq!(Chord::parse("Ctrl+"), None);
        assert_eq!(Chord::parse("Hyper+x"), None);
    }

    #[test]
    fn own_keys_win() {
        let own = |list: &[(&str, &str)]| {
            Keymap::new(&list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect())
        };
        let map = own(&[
            ("rename", "F2"),
            ("quit", ""),
            ("open", "Ctrl+O"),
            ("goto", "x Up"),
        ]);
        assert_eq!(map.cmd(chord("F2")), Some(Cmd::Rename));
        assert_eq!(map.cmd(chord("Shift+F6")), None, "all the usual ones replaced");
        assert_eq!(map.shown(Cmd::Reload), "Ctrl+R", "its other key is left");
        assert_eq!(map.cmd(chord("Ctrl+Q")), None);
        assert_eq!(map.cmd(chord("Enter")), Some(Cmd::Open), "always");
        assert_eq!(map.cmd(chord("Ctrl+O")), Some(Cmd::Open));
        assert_eq!(map.shown(Cmd::Goto), "", "letters and arrows are not taken");
    }
}
