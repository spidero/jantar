//! The commands of amber and the menu bar that lists them (File, Mark, Commands, View,
//! Help), each with its key. The function key bar and the keys reach the same commands.

use crate::tr::Msg;

/// Everything amber can be told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cmd {
    Open,
    OpenWith,
    View,
    Edit,
    Properties,
    Perms,
    Rename,
    MultiRename,
    Copy,
    Move,
    NewFolder,
    NewFile,
    /// A terminal window in the shown folder.
    Terminal,
    /// The file under the cursor into parts, and parts into a file.
    Split,
    Join,
    /// The checksums of the file under the cursor.
    Checksums,
    Trash,
    Pack,
    Unpack,
    WriteImage,
    Quit,
    MarkToggle,
    MarkAll,
    UnmarkAll,
    InvertMarks,
    MarkMask,
    UnmarkMask,
    /// Mark what differs between the two folders.
    Compare,
    /// Two files side by side.
    CompareFiles,
    Sync,
    /// All the files from the subfolders in one list, and back.
    AllFiles,
    /// Files that are the same.
    Duplicates,
    ClipCopy,
    ClipCut,
    Paste,
    Goto,
    Places,
    /// The right panel's list of places.
    PlacesRight,
    /// Mount a server and show it.
    Connect,
    /// Unmount the server the active panel is on.
    Disconnect,
    Search,
    Favourites,
    AddFavourite,
    RemoveFavourite,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    Back,
    Forward,
    /// The folder above.
    Up,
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
    /// The active panel as a list, or with icons and thumbnails.
    ListView,
    Icons,
    /// Count the folders' sizes for the Size column.
    FolderSizes,
    /// Show only the names with the typed text.
    Filter,
    Hidden,
    Panels,
    /// The sidebar on the left (`[amber] sidebar`).
    Sidebar,
    /// The file under the cursor shown in the other panel's place.
    QuickView,
    /// View > Columns…: which plugins' columns the panels show.
    Columns,
    Menu,
    /// The menu of the entry under the cursor.
    ContextMenu,
    Keys,
    /// Help > Change shortcuts…
    Shortcuts,
    About,
    Settings,
}

/// One line of a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub msg: Msg,
    pub cmd: Cmd,
}

const fn item(msg: Msg, cmd: Cmd) -> Option<Item> {
    Some(Item { msg, cmd })
}

/// `None` is a separator.
pub type Menu = (Msg, &'static [Option<Item>]);

pub const MENUS: [Menu; 5] = [
    (
        Msg::MenuFile,
        &[
            item(Msg::Open, Cmd::Open),
            item(Msg::OpenWith, Cmd::OpenWith),
            item(Msg::View, Cmd::View),
            item(Msg::Edit, Cmd::Edit),
            item(Msg::Rename, Cmd::Rename),
            item(Msg::MultiRename, Cmd::MultiRename),
            item(Msg::Copy, Cmd::Copy),
            item(Msg::Move, Cmd::Move),
            item(Msg::NewFolder, Cmd::NewFolder),
            item(Msg::NewFile, Cmd::NewFile),
            item(Msg::ToTrash, Cmd::Trash),
            item(Msg::Pack, Cmd::Pack),
            item(Msg::Unpack, Cmd::Unpack),
            item(Msg::Split, Cmd::Split),
            item(Msg::Join, Cmd::Join),
            item(Msg::WriteImage, Cmd::WriteImage),
            item(Msg::Properties, Cmd::Properties),
            item(Msg::ChangePerms, Cmd::Perms),
            item(Msg::Checksums, Cmd::Checksums),
            None,
            item(Msg::Quit, Cmd::Quit),
        ],
    ),
    (
        Msg::MenuMark,
        &[
            item(Msg::MarkToggle, Cmd::MarkToggle),
            item(Msg::MarkAll, Cmd::MarkAll),
            item(Msg::UnmarkAll, Cmd::UnmarkAll),
            item(Msg::InvertMarks, Cmd::InvertMarks),
            None,
            item(Msg::MarkMask, Cmd::MarkMask),
            item(Msg::UnmarkMask, Cmd::UnmarkMask),
            item(Msg::Compare, Cmd::Compare),
            item(Msg::CompareFiles, Cmd::CompareFiles),
            None,
            item(Msg::ClipCopy, Cmd::ClipCopy),
            item(Msg::ClipCut, Cmd::ClipCut),
            item(Msg::Paste, Cmd::Paste),
        ],
    ),
    (
        Msg::MenuCommands,
        &[
            item(Msg::Goto, Cmd::Goto),
            item(Msg::Places, Cmd::Places),
            item(Msg::Connect, Cmd::Connect),
            item(Msg::Search, Cmd::Search),
            item(Msg::Sync, Cmd::Sync),
            item(Msg::AllFiles, Cmd::AllFiles),
            item(Msg::Duplicates, Cmd::Duplicates),
            item(Msg::Terminal, Cmd::Terminal),
            item(Msg::Favourites, Cmd::Favourites),
            item(Msg::Back, Cmd::Back),
            item(Msg::Forward, Cmd::Forward),
            item(Msg::HomeDir, Cmd::Home),
            item(Msg::Swap, Cmd::Swap),
            item(Msg::Reload, Cmd::Reload),
            None,
            item(Msg::NewTab, Cmd::NewTab),
            item(Msg::CloseTab, Cmd::CloseTab),
            item(Msg::NextTab, Cmd::NextTab),
            None,
            item(Msg::Restore, Cmd::Restore),
            item(Msg::DeleteForever, Cmd::Delete),
            item(Msg::EmptyTrash, Cmd::EmptyTrash),
        ],
    ),
    (
        Msg::MenuView,
        &[
            item(Msg::SortName, Cmd::SortName),
            item(Msg::SortExt, Cmd::SortExt),
            item(Msg::SortDate, Cmd::SortDate),
            item(Msg::SortSize, Cmd::SortSize),
            None,
            item(Msg::ListView, Cmd::ListView),
            item(Msg::IconView, Cmd::Icons),
            None,
            item(Msg::FolderSizes, Cmd::FolderSizes),
            item(Msg::Filter, Cmd::Filter),
            item(Msg::HiddenFiles, Cmd::Hidden),
            item(Msg::TwoPanels, Cmd::Panels),
            item(Msg::Columns, Cmd::Columns),
            item(Msg::Sidebar, Cmd::Sidebar),
            item(Msg::QuickView, Cmd::QuickView),
            None,
            item(Msg::Settings, Cmd::Settings),
        ],
    ),
    (
        Msg::MenuHelp,
        &[
            item(Msg::KeysHelp, Cmd::Keys),
            item(Msg::Shortcuts, Cmd::Shortcuts),
            item(Msg::About, Cmd::About),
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

/// What a line of a [`Popup`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopAct {
    Cmd(Cmd),
    /// Show this folder in the popup's panel.
    Go(std::path::PathBuf),
    /// Connect to the server at this address (and show it in the popup's panel).
    Connect(String),
    /// Add this folder to the sidebar (`[amber] favourites`), or take it off.
    Pin(std::path::PathBuf),
    Unpin(std::path::PathBuf),
    /// Show this folder in a new window.
    Window(std::path::PathBuf),
}

/// One line of a [`Popup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopItem {
    pub label: String,
    /// Its key, or a note on the right ("" without one).
    pub key: String,
    /// An icon by its name.
    pub icon: Option<&'static str>,
    pub enabled: bool,
    pub act: PopAct,
}

/// A small menu where it was asked for: the context menu of an entry, the list of
/// drives and places. `None` lines are separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    /// Its top left corner, in buffer pixels.
    pub at: (u32, u32),
    /// The panel it is about.
    pub panel: usize,
    pub items: Vec<Option<PopItem>>,
    pub sel: Option<usize>,
}

impl Popup {
    pub fn new(at: (u32, u32), panel: usize, items: Vec<Option<PopItem>>) -> Self {
        let mut p = Self {
            at,
            panel,
            items,
            sel: None,
        };
        p.sel = p.step(1);
        p
    }

    /// The next usable line in direction `dir` (wrapping).
    pub fn step(&self, dir: isize) -> Option<usize> {
        let n = self.items.len() as isize;
        let mut i = self.sel.map_or(if dir > 0 { -1 } else { n }, |f| f as isize);
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if let Some(Some(it)) = self.items.get(i as usize)
                && it.enabled
            {
                return Some(i as usize);
            }
        }
        self.sel
    }

    /// What line `i` does, when it can be used.
    pub fn act(&self, i: usize) -> Option<PopAct> {
        self.items
            .get(i)
            .and_then(Option::as_ref)
            .filter(|it| it.enabled)
            .map(|it| it.act.clone())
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
        assert_eq!(o.cmd(), Some(Cmd::Checksums));
        // In the commands menu without the Trash items.
        let no_trash = |c: Cmd| !matches!(c, Cmd::Restore | Cmd::Delete | Cmd::EmptyTrash);
        let mut o = Open::new(2, true, no_trash);
        o.item = o.step(o.item, -1, &no_trash);
        assert_eq!(o.cmd(), Some(Cmd::NextTab));
        o.item = o.step(o.item, 1, &no_trash);
        assert_eq!(o.cmd(), Some(Cmd::Goto));
        assert_eq!(Open::new(7, false, all).menu, 2);
    }

    #[test]
    fn popup_skips_separators_and_disabled_lines() {
        let line = |cmd, enabled| {
            Some(PopItem {
                label: String::new(),
                key: String::new(),
                icon: None,
                enabled,
                act: PopAct::Cmd(cmd),
            })
        };
        let mut p = Popup::new(
            (0, 0),
            0,
            vec![
                line(Cmd::Open, false),
                line(Cmd::View, true),
                None,
                line(Cmd::Edit, true),
            ],
        );
        assert_eq!(p.sel, Some(1));
        p.sel = p.step(1);
        assert_eq!(p.sel, Some(3));
        p.sel = p.step(1);
        assert_eq!(p.sel, Some(1));
        assert_eq!(p.act(0), None);
        assert_eq!(p.act(3), Some(PopAct::Cmd(Cmd::Edit)));
    }
}
