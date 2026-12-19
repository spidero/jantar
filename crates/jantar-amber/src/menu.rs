//! The commands of amber and the menu bar that lists them (File, Mark, Commands, View,
//! Help), each with its key. The function key bar and the keys reach the same commands.

use crate::tr::Msg;

/// Everything amber can be told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Open,
    Rename,
    Copy,
    Move,
    NewFolder,
    Trash,
    Quit,
    MarkToggle,
    MarkAll,
    UnmarkAll,
    InvertMarks,
    Goto,
    Back,
    Forward,
    Home,
    Reload,
    Swap,
    Restore,
    Delete,
    EmptyTrash,
    SortName,
    SortExt,
    SortDate,
    SortSize,
    Hidden,
    Panels,
    Menu,
    Keys,
    About,
}

/// One line of a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub msg: Msg,
    /// Its key, as shown ("" without one).
    pub key: &'static str,
    pub cmd: Cmd,
}

const fn item(msg: Msg, key: &'static str, cmd: Cmd) -> Option<Item> {
    Some(Item { msg, key, cmd })
}

/// `None` is a separator.
pub type Menu = (Msg, &'static [Option<Item>]);

pub const MENUS: [Menu; 5] = [
    (
        Msg::MenuFile,
        &[
            item(Msg::Open, "Enter", Cmd::Open),
            item(Msg::Rename, "F2", Cmd::Rename),
            item(Msg::Copy, "F5", Cmd::Copy),
            item(Msg::Move, "F6", Cmd::Move),
            item(Msg::NewFolder, "F7", Cmd::NewFolder),
            item(Msg::ToTrash, "F8", Cmd::Trash),
            None,
            item(Msg::Quit, "F10", Cmd::Quit),
        ],
    ),
    (
        Msg::MenuMark,
        &[
            item(Msg::MarkToggle, "Insert", Cmd::MarkToggle),
            item(Msg::MarkAll, "Ctrl+A", Cmd::MarkAll),
            item(Msg::UnmarkAll, "Ctrl+Shift+A", Cmd::UnmarkAll),
            item(Msg::InvertMarks, "Num *", Cmd::InvertMarks),
        ],
    ),
    (
        Msg::MenuCommands,
        &[
            item(Msg::Goto, "Ctrl+L", Cmd::Goto),
            item(Msg::Back, "Alt+←", Cmd::Back),
            item(Msg::Forward, "Alt+→", Cmd::Forward),
            item(Msg::HomeDir, "Alt+Home", Cmd::Home),
            item(Msg::Swap, "Ctrl+U", Cmd::Swap),
            item(Msg::Reload, "Ctrl+R", Cmd::Reload),
            None,
            item(Msg::Restore, "", Cmd::Restore),
            item(Msg::DeleteForever, "", Cmd::Delete),
            item(Msg::EmptyTrash, "", Cmd::EmptyTrash),
        ],
    ),
    (
        Msg::MenuView,
        &[
            item(Msg::SortName, "Ctrl+F3", Cmd::SortName),
            item(Msg::SortExt, "Ctrl+F4", Cmd::SortExt),
            item(Msg::SortDate, "Ctrl+F5", Cmd::SortDate),
            item(Msg::SortSize, "Ctrl+F6", Cmd::SortSize),
            None,
            item(Msg::HiddenFiles, "Ctrl+H", Cmd::Hidden),
            item(Msg::TwoPanels, "Ctrl+P", Cmd::Panels),
        ],
    ),
    (
        Msg::MenuHelp,
        &[
            item(Msg::KeysHelp, "F1", Cmd::Keys),
            item(Msg::About, "", Cmd::About),
        ],
    ),
];

/// How a command looks in its menu right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub enabled: bool,
    /// A tick (on/off) for settings; `None` for plain commands.
    pub checked: Option<bool>,
}

/// The open menu and its highlighted item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    pub menu: usize,
    pub item: Option<usize>,
}

impl Open {
    pub fn items(&self) -> &'static [Option<Item>] {
        MENUS.get(self.menu).map_or(&[], |m| m.1)
    }

    /// Menu `menu` opened, its first usable item highlighted when `select`.
    pub fn new(menu: usize, select: bool, enabled: impl Fn(Cmd) -> bool) -> Self {
        let mut o = Self {
            menu: menu % MENUS.len(),
            item: None,
        };
        if select {
            o.item = o.step(None, 1, &enabled);
        }
        o
    }

    /// The next usable item after `from` in direction `dir` (wrapping).
    pub fn step(&self, from: Option<usize>, dir: isize, enabled: &impl Fn(Cmd) -> bool) -> Option<usize> {
        let items = self.items();
        let n = items.len() as isize;
        let mut i = from.map_or(if dir > 0 { -1 } else { n }, |f| f as isize);
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if let Some(Some(it)) = items.get(i as usize)
                && enabled(it.cmd)
            {
                return Some(i as usize);
            }
        }
        from
    }

    /// The highlighted command.
    pub fn cmd(&self) -> Option<Cmd> {
        self.item
            .and_then(|i| self.items().get(i).copied().flatten())
            .map(|it| it.cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_through_a_menu_skips_separators_and_disabled_items() {
        let all = |_: Cmd| true;
        let mut o = Open::new(0, true, all);
        assert_eq!(o.cmd(), Some(Cmd::Open));
        o.item = o.step(o.item, -1, &all);
        assert_eq!(o.cmd(), Some(Cmd::Quit));
        o.item = o.step(o.item, -1, &all);
        assert_eq!(o.cmd(), Some(Cmd::Trash));
        // In the commands menu without the Trash items.
        let no_trash = |c: Cmd| !matches!(c, Cmd::Restore | Cmd::Delete | Cmd::EmptyTrash);
        let mut o = Open::new(2, true, no_trash);
        o.item = o.step(o.item, -1, &no_trash);
        assert_eq!(o.cmd(), Some(Cmd::Reload));
        o.item = o.step(o.item, 1, &no_trash);
        assert_eq!(o.cmd(), Some(Cmd::Goto));
        assert_eq!(Open::new(7, false, all).menu, 2);
    }
}
