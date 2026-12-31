//! Layout and drawing of the window: the panels, the function key bar, the dialog and
//! the progress of a running operation. Everything in buffer (physical) pixels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jantar_config::{Color, Lang};
use jantar_ui::{Rect, Style, Text, line_height};
use jantar_xdg::{icons::Icons, mime::MimeDb};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

use crate::dialog::{Dialog, Press, Row, caret_in};
use crate::keys::Keymap;
use crate::menu::{self, Cmd, MENUS, PopAct, PopItem, Popup};
use crate::ops::{Job, Kind};
use crate::panel::{Entry, Panel, SortKey};
use crate::pathbar::{self, PathEdit};
use crate::thumbs::{self, Thumbs};
use crate::tr::{self, Msg, tr};

/// The bar: a command and what it is called there; its key is the one it has now.
pub const KEYS: [(Cmd, Msg); 9] = [
    (Cmd::Keys, Msg::MenuHelp),
    (Cmd::Reload, Msg::Reload),
    (Cmd::View, Msg::View),
    (Cmd::Edit, Msg::Edit),
    (Cmd::Copy, Msg::Copy),
    (Cmd::Move, Msg::Move),
    (Cmd::NewFolder, Msg::NewFolder),
    (Cmd::Trash, Msg::ToTrash),
    (Cmd::Menu, Msg::Menu),
];

/// Theme colors and font.
pub struct Look {
    pub bg: Color,
    pub fg: Color,
    pub accent: Color,
    pub font: String,
    /// Font size in logical pixels.
    pub font_px: f32,
}

/// Where a panel is in the window.
#[derive(Debug, Clone, Copy)]
pub struct PanelBox {
    pub index: usize,
    pub x: u32,
    pub w: u32,
    /// The tab row (as tall as [`Layout::tab_h`], 0 without tabs).
    pub tabs_y: u32,
    /// The title line (the folder).
    pub top_y: u32,
    pub head_y: u32,
    pub rows_y: u32,
    pub rows: usize,
    pub foot_y: u32,
    /// The entries as icons ([`Layout::set_grid`]); `rows` are then rows of cells.
    pub grid: Option<Grid>,
}

/// The icon view of a panel, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub cols: usize,
    pub cell_w: u32,
    pub cell_h: u32,
    pub icon: u32,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub w: u32,
    pub h: u32,
    /// Scale factor (buffer pixels per logical pixel).
    pub s: f32,
    pub px: f32,
    pub lh: u32,
    pub path_h: u32,
    pub row_h: u32,
    /// The tab row over each panel; 0 when no panel has more than one tab.
    pub tab_h: u32,
    /// The menu bar at the top.
    pub menu: Rect,
    pub bar: Rect,
    pub panels: Vec<PanelBox>,
    /// Where the line between two panels can be dragged (a little wider than it).
    pub divider: Option<Rect>,
    /// The sidebar on the left (`[amber] sidebar`), from the menu bar down to the key bar.
    pub side: Option<Rect>,
    /// Where the line right of the sidebar can be dragged (a little wider than it).
    pub side_edge: Option<Rect>,
    /// Where the panels are: from `area_x`, `area_w` wide.
    pub area_x: u32,
    /// The panel whose place the quick view takes.
    pub cover: Option<usize>,
    pub area_w: u32,
}

/// The sidebar's usual width, how narrow it can be dragged, and the narrowest window that
/// has one (logical pixels).
pub const SIDEBAR_W: f32 = 210.0;
pub const SIDEBAR_MIN: f32 = 120.0;
pub const SIDEBAR_LEAST: f32 = 640.0;

/// The widest the sidebar can be: a share of the window, so the panels keep their room.
const SIDEBAR_MOST: f32 = 0.4;

/// The sidebar's width (logical pixels) in a window `window` wide, when `width` is wanted.
pub fn sidebar_width(width: f32, window: f32) -> f32 {
    width.min(window * SIDEBAR_MOST).max(SIDEBAR_MIN)
}

/// How far each panel can be narrowed: a share of the width.
pub const SPLIT_MIN: f32 = 0.15;

/// The names under icons: this part of the font's size.
const GRID_TEXT: f32 = 0.9;

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// An entry (index in the listing, `top` not added) of a panel.
    Row {
        panel: usize,
        row: usize,
    },
    /// The path line of a panel.
    Path(usize),
    /// The line between the panels.
    Divider,
    /// The line between the sidebar and the panels.
    SideEdge,
    /// The sidebar (what is on it: [`Geometry`]).
    Side,
    /// Elsewhere on a panel.
    Panel(usize),
    /// The quick view, in a panel's place.
    Cover,
    Key(Cmd),
    /// The menu bar (which title: [`Geometry`]).
    Menu,
    Nothing,
}

fn dp(s: f32, v: f32) -> u32 {
    (v * s).round() as u32
}

impl Layout {
    /// The layout of a `w`×`h` buffer at scale `s`, showing panels `visible`, with a
    /// tab row when `tabs`; two panels share the width at `split` (the left one's part).
    /// With `sidebar` (its width in logical pixels, and room for it) the sidebar is on the left.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        w: u32,
        h: u32,
        s: f32,
        font_px: f32,
        visible: &[usize],
        tabs: bool,
        split: f32,
        sidebar: Option<f32>,
    ) -> Self {
        let px = font_px * s;
        let lh = line_height(px);
        let path_h = lh + dp(s, 12.0);
        let head_h = lh + dp(s, 6.0);
        let row_h = lh.max(dp(s, 16.0)) + dp(s, 8.0);
        let foot_h = lh + dp(s, 10.0);
        let bar_h = lh + dp(s, 14.0);
        let menu_h = lh + dp(s, 10.0);
        let tab_h = if tabs {
            line_height(px * 0.9) + dp(s, 10.0)
        } else {
            0
        };
        let menu = Rect {
            x: 0,
            y: 0,
            w,
            h: menu_h,
        };
        let bar = Rect {
            x: 0,
            y: h.saturating_sub(bar_h),
            w,
            h: bar_h,
        };
        let gap = dp(s, 1.0).max(1);
        let side = sidebar.filter(|_| w >= dp(s, SIDEBAR_LEAST)).map(|width| Rect {
            x: 0,
            y: menu_h,
            w: dp(s, sidebar_width(width, w as f32 / s)),
            h: bar.y.saturating_sub(menu_h),
        });
        let area_x = side.map_or(0, |r| r.w + gap);
        let area_w = w.saturating_sub(area_x);
        let n = visible.len().max(1) as u32;
        let room = area_w.saturating_sub(gap * (n - 1));
        let first = if n == 2 {
            (room as f32 * split.clamp(SPLIT_MIN, 1.0 - SPLIT_MIN)).round() as u32
        } else {
            room
        };
        let foot_y = bar.y.saturating_sub(foot_h);
        let tabs_y = menu_h;
        let top_y = menu_h + tab_h;
        let head_y = top_y + path_h;
        let rows_y = head_y + head_h;
        let rows = (foot_y.saturating_sub(rows_y) / row_h.max(1)) as usize;
        let panels = visible
            .iter()
            .enumerate()
            .map(|(i, &index)| {
                let x = area_x + if i == 0 { 0 } else { first + gap };
                PanelBox {
                    index,
                    x,
                    w: if i as u32 == n - 1 { w - x } else { first },
                    tabs_y,
                    top_y,
                    head_y,
                    rows_y,
                    rows: rows.max(1),
                    foot_y,
                    grid: None,
                }
            })
            .collect();
        let grab = dp(s, 4.0);
        let divider = (n == 2).then(|| Rect {
            x: (area_x + first).saturating_sub(grab),
            y: menu_h,
            w: gap + 2 * grab,
            h: bar.y.saturating_sub(menu_h),
        });
        let side_edge = side.as_ref().map(|r| Rect {
            x: r.w.saturating_sub(grab),
            y: r.y,
            w: gap + 2 * grab,
            h: r.h,
        });
        Self {
            w,
            h,
            s,
            px,
            lh,
            path_h,
            row_h,
            tab_h,
            menu,
            bar,
            panels,
            divider,
            side,
            side_edge,
            area_x,
            cover: None,
            area_w,
        }
    }

    /// Where the quick view is: the whole of the panel it covers.
    pub fn cover_rect(&self) -> Option<Rect> {
        let p = self.panels.iter().find(|p| Some(p.index) == self.cover)?;
        Some(Rect {
            x: p.x,
            y: self.menu.h,
            w: p.w,
            h: self.bar.y.saturating_sub(self.menu.h),
        })
    }

    /// Panel `index` as icons `icon` logical pixels large, the cells filling its width
    /// and height.
    pub fn set_grid(&mut self, index: usize, icon: u32) {
        let icon = dp(self.s, icon as f32);
        let least_w = (icon + dp(self.s, 24.0)).max(dp(self.s, 96.0));
        let least_h = icon + 2 * line_height(self.px * GRID_TEXT) + dp(self.s, 14.0);
        let Some(p) = self.panels.iter_mut().find(|p| p.index == index) else {
            return;
        };
        let cols = (p.w / least_w).max(1);
        let high = p.foot_y.saturating_sub(p.rows_y);
        let rows = (high / least_h).max(1);
        p.rows = rows as usize;
        p.grid = Some(Grid {
            cols: cols as usize,
            cell_w: p.w / cols,
            cell_h: (high / rows).clamp(least_h, least_h * 5 / 4),
            icon,
        });
    }

    /// The rows panel `index` shows at once (a hidden panel: those of the other).
    pub fn rows_of(&self, index: usize) -> usize {
        let p = self.panels.iter().find(|p| p.index == index);
        p.or(self.panels.first()).map_or(1, |p| p.rows)
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        let (x, y) = (x.max(0) as u32, y.max(0) as u32);
        if y < self.menu.h {
            return Hit::Menu;
        }
        if y >= self.bar.y {
            let each = self.w / KEYS.len() as u32;
            // The last cell takes the rest of the width.
            let i = ((x / each.max(1)) as usize).min(KEYS.len() - 1);
            return KEYS.get(i).map_or(Hit::Nothing, |k| Hit::Key(k.0));
        }
        if self
            .divider
            .as_ref()
            .is_some_and(|d| inside(d, x as i32, y as i32))
        {
            return Hit::Divider;
        }
        if self
            .side_edge
            .as_ref()
            .is_some_and(|r| inside(r, x as i32, y as i32))
        {
            return Hit::SideEdge;
        }
        if self.side.as_ref().is_some_and(|r| inside(r, x as i32, y as i32)) {
            return Hit::Side;
        }
        for p in &self.panels {
            if x >= p.x && x < p.x + p.w {
                if self.cover == Some(p.index) {
                    return Hit::Cover;
                }
                if y >= p.top_y && y < p.top_y + self.path_h {
                    return Hit::Path(p.index);
                }
                if let Some(g) = p.grid {
                    let (col, row) = (
                        (x - p.x) / g.cell_w,
                        y.checked_sub(p.rows_y).map(|y| y / g.cell_h),
                    );
                    return match row {
                        Some(row) if (row as usize) < p.rows && (col as usize) < g.cols => Hit::Row {
                            panel: p.index,
                            row: row as usize * g.cols + col as usize,
                        },
                        _ => Hit::Panel(p.index),
                    };
                }
                if y >= p.rows_y && y < p.rows_y + p.rows as u32 * self.row_h {
                    let row = ((y - p.rows_y) / self.row_h) as usize;
                    return Hit::Row { panel: p.index, row };
                }
                return Hit::Panel(p.index);
            }
        }
        Hit::Nothing
    }
}

/// What to draw.
pub struct Scene<'a> {
    pub panels: [&'a Panel; 2],
    /// The quick view, as large as [`Layout::cover_rect`].
    pub quick: Option<&'a Pixmap>,
    pub active: usize,
    /// Free bytes on each panel's file system.
    pub free: [Option<u64>; 2],
    pub dialog: Option<&'a Dialog>,
    pub job: Option<&'a Job>,
    pub lang: Lang,
    pub home: Option<&'a Path>,
    /// The open menu.
    pub menu: Option<menu::Open>,
    /// How each command looks in the menus.
    pub state: &'a dyn Fn(Cmd) -> menu::State,
    /// What was typed for the quick search in the active panel.
    pub search: Option<&'a str>,
    /// The active panel's filter is being typed.
    pub filtering: bool,
    /// Each side's tabs (their labels) and which one is shown.
    pub tabs: [Vec<String>; 2],
    pub tab: [usize; 2],
    pub popup: Option<&'a Popup>,
    /// The row a drag from another program would drop into (panel, entry).
    pub drop: Option<(usize, Option<usize>)>,
    /// The path line being typed in.
    pub path_edit: Option<&'a PathEdit>,
    /// The folder of a path line under the pointer (panel, folder): underlined.
    pub crumb: Option<(usize, &'a Path)>,
    /// Plugins' columns and their texts.
    pub plugins: &'a crate::plugins::Plugins,
    /// The Size and Modified columns shown (`[amber] size_column`, `date_column`).
    pub size_column: bool,
    pub date_column: bool,
    /// Columns' widths in characters (`[amber] widths`).
    pub widths: &'a std::collections::BTreeMap<String, u32>,
    /// The sidebar's lines (`None`: a separator) and the one under the pointer.
    pub places: &'a [Option<PopItem>],
    pub place_hover: Option<usize>,
    /// The left panel's part of the width while the line between the panels is dragged.
    pub split: Option<f32>,
    /// What the sidebar tells of the entry under the active panel's cursor.
    pub info: Option<&'a Info>,
    pub keys: &'a Keymap,
    /// Where each panel's icon view has thumbnails from (`None`: icons only).
    pub thumbs: [Option<&'a Thumbs>; 2],
}

/// The entry under the active panel's cursor, as the sidebar tells of it.
#[derive(Debug, Clone)]
pub struct Info {
    pub path: PathBuf,
    pub name: String,
    pub entry: Entry,
    /// What it was read with: read again when they change.
    pub size: u64,
    pub mtime: i64,
    pub arc: bool,
    /// Its type, size, permissions, …: (what, the text).
    pub rows: Vec<(Msg, String)>,
    /// What plugins add (an album's title, a document's pages, …): (what, the text).
    pub extra: Vec<(String, String)>,
}

/// The line before a column's head, dragged to make the column wider or narrower.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub rect: Rect,
    pub panel: usize,
    /// `size`, `date` or a plugin's `"<plugin>.<column>"`.
    pub key: String,
    /// The column's right end, and the line's distance before its left end (device pixels).
    pub right: u32,
    pub before: u32,
    /// A character's width.
    pub unit: u32,
    /// The widest it may be made, in characters (the names keep their room).
    pub most: u32,
}

impl Edge {
    /// The width, in characters, the column gets with the line at `x`.
    pub fn width_at(&self, x: i32) -> u32 {
        let px = self.right as f64 - x as f64 - self.before as f64;
        let most = self
            .most
            .clamp(jantar_config::AMBER_WIDTH_MIN, jantar_config::AMBER_WIDTH_MAX);
        ((px / self.unit.max(1) as f64).round().max(0.0) as u32).clamp(jantar_config::AMBER_WIDTH_MIN, most)
    }
}

/// The places for the caret in a line (x, byte).
type Stops = Vec<(i32, usize)>;

/// Where the drawn controls are, for the pointer.
#[derive(Debug, Clone, Default)]
pub struct Geometry {
    /// The menu titles, in [`MENUS`] order.
    pub titles: Vec<Rect>,
    pub dropdown: Option<Rect>,
    /// The open menu's items (rectangle, index in the menu).
    pub items: Vec<(Rect, usize)>,
    /// Column heads (rectangle, panel, what a click sorts by).
    pub heads: Vec<(Rect, usize, SortKey)>,
    /// Plugins' column heads (rectangle, panel, index in the columns shown).
    pub columns: Vec<(Rect, usize, usize)>,
    /// The lines between column heads that change a column's width.
    pub edges: Vec<Edge>,
    pub dialog: Option<Rect>,
    pub buttons: Vec<Rect>,
    pub check: Option<Rect>,
    /// The dialog's line, and where each place for the caret is in it (x, byte).
    pub field: Option<(Rect, Stops)>,
    /// The rows of the dialog's form (rectangle, index, places for the caret).
    pub rows: Vec<(Rect, usize, Stops)>,
    /// The lines of the dialog's list (rectangle, index).
    pub choices: Vec<(Rect, usize)>,
    /// Tabs (rectangle, panel, index).
    pub tabs: Vec<(Rect, usize, usize)>,
    pub popup: Option<Rect>,
    /// The popup's usable lines (rectangle, index).
    pub pops: Vec<(Rect, usize)>,
    /// The folders offered under the path line (rectangle, index).
    pub sugg: Vec<(Rect, usize)>,
    pub sugg_box: Option<Rect>,
    /// The folders of the path lines a click goes to (rectangle, panel, folder).
    pub crumbs: Vec<(Rect, usize, PathBuf)>,
    /// The sidebar's places (rectangle, index in [`Scene::places`]).
    pub places: Vec<(Rect, usize)>,
}

/// A spot of [`Geometry`] under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Title(usize),
    Item(usize),
    /// In the open menu, not on an item (a separator).
    Dropdown,
    Head(usize, SortKey),
    /// A plugin's column head (panel, index in the columns shown).
    Column(usize, usize),
    /// The line before a column's head (index in [`Geometry::edges`]).
    Edge(usize),
    Button(usize),
    Check,
    /// The dialog's line: the caret goes to the byte at that place.
    Field(usize),
    /// A row of the dialog's form, and the byte of its line at that place.
    Row(usize, usize),
    /// A line of the dialog's list.
    Choice(usize),
    /// In the dialog, on nothing.
    Dialog,
    Tab(usize, usize),
    /// A folder offered under the path line.
    Sugg(usize),
    /// Under the path line, not on a folder.
    SuggBox,
    Pop(usize),
    /// In the popup, not on a usable line.
    PopBox,
    /// A place on the sidebar (index in [`Scene::places`]).
    Place(usize),
    /// None of these: the layout says what is there.
    Other,
}

impl Geometry {
    /// The folder of a path line at (`x`, `y`): its panel and path.
    pub fn crumb(&self, x: i32, y: i32) -> Option<(usize, &Path)> {
        self.crumbs
            .iter()
            .find(|(r, _, _)| inside(r, x, y))
            .map(|(_, side, p)| (*side, p.as_path()))
    }
}

pub fn inside(r: &Rect, x: i32, y: i32) -> bool {
    x >= r.x as i32 && y >= r.y as i32 && x < (r.x + r.w) as i32 && y < (r.y + r.h) as i32
}

/// The byte of the caret's place nearest to `x`.
fn nearest(stops: &[(i32, usize)], x: i32) -> usize {
    stops
        .iter()
        .min_by_key(|(sx, _)| (sx - x).abs())
        .map_or(0, |&(_, b)| b)
}

impl Geometry {
    pub fn at(&self, x: i32, y: i32) -> Spot {
        if let Some(d) = &self.dialog {
            if let Some(i) = self.buttons.iter().position(|r| inside(r, x, y)) {
                return Spot::Button(i);
            }
            if self.check.as_ref().is_some_and(|r| inside(r, x, y)) {
                return Spot::Check;
            }
            if let Some((r, stops)) = &self.field
                && inside(r, x, y)
            {
                return Spot::Field(nearest(stops, x));
            }
            if let Some((_, i, stops)) = self.rows.iter().find(|(r, _, _)| inside(r, x, y)) {
                return Spot::Row(*i, nearest(stops, x));
            }
            if let Some(&(_, i)) = self.choices.iter().find(|(r, _)| inside(r, x, y)) {
                return Spot::Choice(i);
            }
            return if inside(d, x, y) {
                Spot::Dialog
            } else {
                Spot::Other
            };
        }
        if let Some(p) = &self.popup {
            if let Some(&(_, i)) = self.pops.iter().find(|(r, _)| inside(r, x, y)) {
                return Spot::Pop(i);
            }
            if inside(p, x, y) {
                return Spot::PopBox;
            }
        }
        if let Some(&(_, i)) = self.sugg.iter().find(|(r, _)| inside(r, x, y)) {
            return Spot::Sugg(i);
        }
        if self.sugg_box.as_ref().is_some_and(|r| inside(r, x, y)) {
            return Spot::SuggBox;
        }
        if let Some(&(_, p, i)) = self.tabs.iter().find(|(r, _, _)| inside(r, x, y)) {
            return Spot::Tab(p, i);
        }
        // An open menu lies over the sidebar: its items come first.
        if let Some(&(_, i)) = self.items.iter().find(|(r, _)| inside(r, x, y)) {
            return Spot::Item(i);
        }
        if self.dropdown.as_ref().is_some_and(|r| inside(r, x, y)) {
            return Spot::Dropdown;
        }
        if let Some(&(_, i)) = self.places.iter().find(|(r, _)| inside(r, x, y)) {
            return Spot::Place(i);
        }
        if let Some(i) = self.titles.iter().position(|r| inside(r, x, y)) {
            return Spot::Title(i);
        }
        if let Some(i) = self.edges.iter().position(|e| inside(&e.rect, x, y)) {
            return Spot::Edge(i);
        }
        if let Some(&(_, p, i)) = self.columns.iter().find(|(r, _, _)| inside(r, x, y)) {
            return Spot::Column(p, i);
        }
        if let Some(&(_, p, k)) = self.heads.iter().find(|(r, _, _)| inside(r, x, y)) {
            return Spot::Head(p, k);
        }
        Spot::Other
    }
}

/// amber's icon (installed as `jantar-amber` in the hicolor theme).
const OWN_ICON: &[u8] = include_bytes!("../../../dist/icons/jantar-amber.svg");

/// Icons kept before all are let go (sizes change with the scale and the settings).
const ICONS_KEPT: usize = 512;

/// File type icons, rendered once per size.
pub struct IconCache {
    icons: Icons,
    mime: MimeDb,
    map: HashMap<String, Option<Pixmap>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            icons: Icons::new(),
            mime: MimeDb::load(),
            map: HashMap::new(),
        }
    }

    fn keep(&mut self, key: &str, icon: Option<Pixmap>) {
        if self.map.len() >= ICONS_KEPT {
            self.map.clear();
        }
        self.map.insert(key.to_string(), icon);
    }

    /// The MIME type of a file by its name.
    pub fn mime_of(&self, name: &str) -> Option<&str> {
        self.mime.for_name(name)
    }

    /// An icon of the theme by its name. Symbolic icons (drawn in black) and one-color ones
    /// are drawn in `on.0`, the color of the text beside them, for the background `on.1`:
    /// so they show on a dark theme too.
    pub fn named(&mut self, name: &str, px: u32, on: Ink) -> Option<&Pixmap> {
        let key = icon_key(&format!("#{name}"), px, on);
        if !self.map.contains_key(&key) {
            // amber's own icon is built in: a theme looking for it falls back to
            // "jantar" (the name cut at its dash), Jantar's logo.
            if name == "jantar-amber" {
                let icon = jantar_xdg::icons::render_svg_data(OWN_ICON, px);
                self.keep(&key, icon);
                return self.map.get(&key).and_then(Option::as_ref);
            }
            // Some themes (Adwaita) have only the symbolic one.
            let found = self.icons.lookup_any(&[name, &format!("{name}-symbolic")], px, 1);
            let icon = found.and_then(|p| render_on(&p, px, on));
            self.keep(&key, icon);
        }
        self.map.get(&key).and_then(Option::as_ref)
    }

    /// The icon of an entry; one-color icons as in [`IconCache::named`].
    fn get(&mut self, dir: &Path, e: &Entry, px: u32, on: Ink) -> Option<&Pixmap> {
        let names: Vec<String> = if e.is_parent() {
            vec!["go-up".into(), "folder".into()]
        } else if e.dir {
            vec!["folder".into()]
        } else {
            self.mime.icon_names(&dir.join(&e.name))
        };
        let key = icon_key(&names.join(","), px, on);
        if !self.map.contains_key(&key) {
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let icon = self
                .icons
                .lookup_any(&refs, px, 1)
                .and_then(|p| render_on(&p, px, on));
            self.keep(&key, icon);
        }
        self.map.get(&key).and_then(Option::as_ref)
    }
}

/// The color of the text beside an icon and the one under both.
type Ink = (Color, Color);

fn icon_key(name: &str, px: u32, (ink, paper): Ink) -> String {
    let hex = |c: Color| format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    format!("{name}@{px}/{}/{}", hex(ink), hex(paper))
}

fn render_on(path: &Path, px: u32, (ink, paper): Ink) -> Option<Pixmap> {
    let rgb = |c: Color| [c.r, c.g, c.b];
    jantar_xdg::icons::render_on(path, px, rgb(ink), rgb(paper))
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 255,
    }
}

/// Black or white, whichever reads better on `c`.
pub fn on(c: Color) -> Color {
    let (white, black) = (Color::rgb(255, 255, 255), Color::rgb(24, 24, 24));
    if c.contrast(white) >= c.contrast(black) {
        white
    } else {
        black
    }
}

pub fn fill(pm: &mut Pixmap, x: u32, y: u32, w: u32, h: u32, c: Color) {
    let Some(rect) = tiny_skia::Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = false;
    pm.fill_rect(rect, &paint, Transform::identity(), None);
}

pub fn outline(pm: &mut Pixmap, x: u32, y: u32, w: u32, h: u32, t: u32, c: Color) {
    fill(pm, x, y, w, t, c);
    fill(pm, x, (y + h).saturating_sub(t), w, t, c);
    fill(pm, x, y, t, h, c);
    fill(pm, (x + w).saturating_sub(t), y, t, h, c);
}

/// A path for the title line: `~` for the home folder, the Trash by its name.
pub fn shown_path(panel: &Panel, lang: Lang, home: Option<&Path>) -> String {
    let path = folder_path(panel, lang, home);
    if let Some((n, extra)) = panel.duplicates() {
        let what = tr(lang, Msg::DuplicatesFound)
            .replace("{n}", &n.to_string())
            .replace("{size}", &tr::size(lang, extra));
        return format!("{path} — {}: {what}", tr(lang, Msg::Results));
    }
    match &panel.found {
        Some(what) => format!("{path} — {}: {what}", tr(lang, Msg::Results)),
        None => path,
    }
}

fn folder_path(panel: &Panel, lang: Lang, home: Option<&Path>) -> String {
    if let Some(arc) = &panel.arc {
        // Inside an archive: its folder, its name, the folder inside.
        let name = arc.file.file_name().unwrap_or_default().to_string_lossy();
        let dir = home_path(&panel.dir, home);
        let dir = dir.trim_end_matches('/');
        return if arc.inner.is_empty() {
            format!("{dir}/{name}")
        } else {
            format!("{dir}/{name}/{}", arc.inner)
        };
    }
    if let Some(root) = &panel.trash_root
        && let Ok(rest) = panel.dir.strip_prefix(root)
    {
        let rest = rest.display().to_string();
        let trash = tr(lang, Msg::Trash);
        return if rest.is_empty() {
            trash.into()
        } else {
            format!("{trash}/{rest}")
        };
    }
    home_path(&panel.dir, home)
}

/// The path line's text when it is typed in: the folder on disk, `~` for the home folder.
pub fn edit_path(panel: &Panel, home: Option<&Path>) -> String {
    disk_path(panel, home)
}

fn disk_path(panel: &Panel, home: Option<&Path>) -> String {
    home_only(&panel.dir, home)
}

/// The folders a shown path ([`home_path`]) is made of: where each name is in it (bytes,
/// end not included) and the folder it stands for, from the top (`/` or `~`) down to
/// `path` itself.
pub fn crumbs(path: &Path, home: Option<&Path>) -> Vec<(usize, usize, PathBuf)> {
    crumbs_in(path, home, &crate::servers::roots())
}

/// [`crumbs`] with the servers' folders `roots` (folder, name).
fn crumbs_in(path: &Path, home: Option<&Path>, roots: &[(PathBuf, String)]) -> Vec<(usize, usize, PathBuf)> {
    let Some((base, label, rest)) = base_of(path, home, roots) else {
        return Vec::new();
    };
    let mut out = vec![(0, label.len(), base.clone())];
    // "~/" or "/" (or the server's name and "/") before the first name.
    let mut at = if label.ends_with('/') {
        label.len()
    } else {
        label.len() + 1
    };
    let mut dir = base;
    for part in rest.components() {
        let name = part.as_os_str().to_string_lossy();
        dir.push(part);
        out.push((at, at + name.len(), dir.clone()));
        at += name.len() + 1;
    }
    out
}

/// The folder a shown path starts from: a server's folder (shown as its address), the
/// home folder (`~`) or the root (`/`); with the rest of `path` under it.
fn base_of<'a>(
    path: &'a Path,
    home: Option<&Path>,
    roots: &[(PathBuf, String)],
) -> Option<(PathBuf, String, &'a Path)> {
    if let Some((root, name)) = roots.iter().find(|(r, _)| path.starts_with(r)) {
        return Some((root.clone(), name.clone(), path.strip_prefix(root).ok()?));
    }
    if let Some(h) = home
        && let Ok(rest) = path.strip_prefix(h)
    {
        return Some((h.to_path_buf(), "~".into(), rest));
    }
    let rest = path.strip_prefix("/").ok()?;
    Some((PathBuf::from("/"), "/".into(), rest))
}

/// A path as it is shown: the home folder as `~`, a server's folder as its address.
pub fn home_path(path: &Path, home: Option<&Path>) -> String {
    shown_in(path, home, &crate::servers::roots())
}

fn shown_in(path: &Path, home: Option<&Path>, roots: &[(PathBuf, String)]) -> String {
    match base_of(path, home, roots) {
        Some((_, label, rest)) if rest.as_os_str().is_empty() => label,
        Some((_, label, rest)) if label.ends_with('/') => format!("{label}{}", rest.display()),
        Some((_, label, rest)) => format!("{label}/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A path as typed in: the home folder as `~` (a server's folder as it is on disk).
pub fn home_only(path: &Path, home: Option<&Path>) -> String {
    shown_in(path, home, &[])
}

pub fn date(mtime: i64) -> String {
    jiff::Timestamp::from_second(mtime)
        .ok()
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
        .and_then(|z| jantar_config::time::format("%Y-%m-%d %H:%M", &z))
        .unwrap_or_default()
}

pub fn draw(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    scene: &Scene,
) -> Geometry {
    let mut geo = Geometry::default();
    pm.fill(tiny_skia::Color::from_rgba8(look.bg.r, look.bg.g, look.bg.b, 255));
    let divider = mix(look.bg, look.fg, 0.15);
    fill(pm, 0, 0, lay.w, lay.bar.y, divider);
    for b in lay.panels.iter().filter(|b| lay.cover != Some(b.index)) {
        draw_panel(pm, text, icons, look, lay, b, scene, &mut geo);
    }
    if let (Some(r), Some(quick)) = (lay.cover_rect(), scene.quick) {
        pm.draw_pixmap(
            r.x as i32,
            r.y as i32,
            quick.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    if let Some(side) = lay.side {
        draw_sidebar(pm, text, icons, look, lay, side, scene, &mut geo);
    }
    if let Some(e) = scene.path_edit
        && let Some(b) = lay.panels.iter().find(|b| b.index == e.side)
    {
        draw_suggestions(pm, text, icons, look, lay, b, e, scene.lang, &mut geo);
    }
    if let Some(split) = scene.split {
        draw_split(pm, text, look, lay, scene.lang, split);
    }
    draw_bar(pm, text, look, lay, scene);
    draw_menu_bar(pm, text, look, lay, scene, &mut geo);
    if let Some(open) = scene.menu {
        draw_dropdown(pm, text, look, lay, scene, open, &mut geo);
    }
    if let Some(popup) = scene.popup {
        draw_popup(pm, text, icons, look, lay, popup, &mut geo);
    }
    if let Some(d) = scene.dialog {
        draw_dialog(pm, text, icons, look, lay, d, scene.lang, &mut geo);
    }
    geo
}

/// The left panel's part of the width, on the line between the panels.
fn draw_split(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, lang: Lang, split: f32) {
    let Some(d) = lay.divider else { return };
    let label = crate::tr::percent(lang, split);
    let st = style(look, lay.px, on(look.accent));
    let label_w = text.measure(&label, &st).0;
    let (w, h) = (label_w + 2 * dp(lay.s, 8.0), lay.lh + 2 * dp(lay.s, 4.0));
    let r = Rect {
        x: (d.x + d.w / 2).saturating_sub(w / 2),
        y: d.y + d.h.saturating_sub(h) / 2,
        w,
        h,
    };
    fill(pm, r.x, r.y, r.w, r.h, look.accent);
    let (tx, ty) = (r.x + (w - label_w) / 2, r.y + (h - lay.lh) / 2);
    text.draw(pm, &label, &st, tx as i32, ty as i32, r);
}

fn draw_menu_bar(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    lay: &Layout,
    scene: &Scene,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let m = lay.menu;
    fill(pm, 0, 0, m.w, m.h, mix(look.bg, look.fg, 0.05));
    let st = style(look, lay.px, look.fg);
    let pad = dp(s, 10.0);
    let mut x = dp(s, 4.0);
    let ty = (m.h.saturating_sub(lay.lh) / 2) as i32;
    for (i, (title, _)) in MENUS.iter().enumerate() {
        let label = tr(scene.lang, *title);
        let w = text.measure(label, &st).0 + 2 * pad;
        let r = Rect { x, y: 0, w, h: m.h };
        let open = scene.menu.is_some_and(|o| o.menu == i);
        let fg = if open {
            fill(pm, r.x, r.y, r.w, r.h, look.accent);
            on(look.accent)
        } else {
            look.fg
        };
        text.draw(pm, label, &style(look, lay.px, fg), (x + pad) as i32, ty, m);
        geo.titles.push(r);
        x += w;
    }
    fill(
        pm,
        0,
        m.h.saturating_sub(dp(s, 1.0).max(1)),
        m.w,
        dp(s, 1.0).max(1),
        mix(look.bg, look.fg, 0.12),
    );
}

fn draw_dropdown(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    lay: &Layout,
    scene: &Scene,
    open: menu::Open,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let Some(title) = geo.titles.get(open.menu).copied() else {
        return;
    };
    let items = open.items();
    let st = style(look, lay.px, look.fg);
    let ks = style(look, lay.px * 0.86, look.fg);
    let pad = dp(s, 10.0);
    let gutter = dp(s, 22.0);
    let label_w = items
        .iter()
        .flatten()
        .map(|it| text.measure(tr(scene.lang, it.msg), &st).0)
        .max()
        .unwrap_or(0);
    let key_w = items
        .iter()
        .flatten()
        .map(|it| text.measure(&scene.keys.shown(it.cmd), &ks).0)
        .max()
        .unwrap_or(0);
    let sep_h = dp(s, 9.0);
    let item_h = lay.row_h;
    let w = gutter + label_w + dp(s, 32.0) + key_w + pad;
    let h = items
        .iter()
        .map(|it| if it.is_some() { item_h } else { sep_h })
        .sum::<u32>()
        + dp(s, 8.0);
    let x = title.x.min(lay.w.saturating_sub(w));
    let y = title.y + title.h;
    let r = Rect { x, y, w, h };
    // A soft shadow, then the box.
    fill(
        pm,
        x + dp(s, 3.0),
        y + dp(s, 3.0),
        w,
        h,
        mix(look.bg, Color::rgb(0, 0, 0), 0.35),
    );
    fill(pm, x, y, w, h, look.bg);
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), mix(look.bg, look.fg, 0.25));
    geo.dropdown = Some(r);
    let muted = mix(look.fg, look.bg, 0.55);
    let mut iy = y + dp(s, 4.0);
    for (i, it) in items.iter().enumerate() {
        let Some(it) = it else {
            fill(
                pm,
                x + pad,
                iy + sep_h / 2,
                w - 2 * pad,
                dp(s, 1.0).max(1),
                mix(look.bg, look.fg, 0.15),
            );
            iy += sep_h;
            continue;
        };
        let state = (scene.state)(it.cmd);
        let row = Rect {
            x: x + dp(s, 3.0),
            y: iy,
            w: w - dp(s, 6.0),
            h: item_h,
        };
        let mut fg = if state.enabled { look.fg } else { muted };
        let mut kfg = mix(fg, look.bg, 0.35);
        if open.item == Some(i) && state.enabled {
            fill(pm, row.x, row.y, row.w, row.h, look.accent);
            fg = on(look.accent);
            kfg = mix(fg, look.accent, 0.25);
        }
        let ty = (iy + item_h.saturating_sub(lay.lh) / 2) as i32;
        if state.checked == Some(true) {
            text.draw(pm, "✓", &style(look, lay.px, fg), (x + dp(s, 7.0)) as i32, ty, r);
        }
        text.draw(
            pm,
            tr(scene.lang, it.msg),
            &style(look, lay.px, fg),
            (x + gutter) as i32,
            ty,
            r,
        );
        let ks = style(look, lay.px * 0.86, kfg);
        let key = scene.keys.shown(it.cmd);
        let kw = text.measure(&key, &ks).0;
        let ky = (iy + item_h.saturating_sub(line_height(lay.px * 0.86)) / 2) as i32;
        text.draw(pm, &key, &ks, (x + w - pad - kw) as i32, ky, r);
        if state.enabled {
            geo.items.push((row, i));
        }
        iy += item_h;
    }
}

/// The tab row over a panel: each tab the name of its folder, the shown one raised.
fn draw_tabs(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    lay: &Layout,
    b: &PanelBox,
    scene: &Scene,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let labels = &scene.tabs[b.index];
    let shown = scene.tab[b.index];
    let active = scene.active == b.index;
    fill(pm, b.x, b.tabs_y, b.w, lay.tab_h, mix(look.bg, look.fg, 0.1));
    if labels.is_empty() {
        return;
    }
    let small = lay.px * 0.9;
    let pad = dp(s, 10.0);
    let gap = dp(s, 2.0).max(1);
    let max_w = (b.w.saturating_sub(dp(s, 8.0)) / labels.len() as u32).min(dp(s, 200.0));
    let mut x = b.x + dp(s, 4.0);
    let top = b.tabs_y + dp(s, 4.0);
    let h = lay.tab_h - dp(s, 4.0);
    for (i, label) in labels.iter().enumerate() {
        let st = style(look, small, look.fg);
        let label = text.ellipsize(label, &st, max_w.saturating_sub(2 * pad));
        let w = (text.measure(&label, &st).0 + 2 * pad).min(max_w);
        let (bg, fg) = if i == shown {
            if active {
                (look.accent, on(look.accent))
            } else {
                (mix(look.bg, look.fg, 0.08), look.fg)
            }
        } else {
            (mix(look.bg, look.fg, 0.16), mix(look.fg, look.bg, 0.3))
        };
        fill(pm, x, top, w, h, bg);
        let clip = Rect { x, y: top, w, h };
        let ty = (top + h.saturating_sub(line_height(small)) / 2) as i32;
        text.draw(pm, &label, &style(look, small, fg), (x + pad) as i32, ty, clip);
        geo.tabs.push((clip, b.index, i));
        x += w + gap;
    }
}

/// The sidebar: places to go to, and at the bottom what the entry under the active
/// panel's cursor is.
#[allow(clippy::too_many_arguments)]
fn draw_sidebar(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    side: Rect,
    scene: &Scene,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let bg = mix(look.bg, look.fg, 0.04);
    fill(pm, side.x, side.y, side.w, side.h, bg);
    let pad = dp(s, 8.0);
    let line = dp(s, 1.0).max(1);
    let small = lay.px * 0.86;
    let small_lh = line_height(small);
    let muted = mix(look.fg, bg, 0.45);
    let bottom = side.y + side.h;

    // The details first, from the bottom up, so the places know their room.
    let mut places_end = bottom;
    if let Some(info) = scene.info {
        let icon_px = dp(s, 32.0);
        let head_h = icon_px + 2 * pad;
        let row_h = 2 * small_lh + dp(s, 4.0);
        let room = side.h.saturating_sub(dp(s, 120.0) + head_h + pad);
        // On a short window the places come first; plugins' lines that do not fit are
        // left out.
        let rows: Vec<(&str, &str)> = info
            .rows
            .iter()
            .map(|(what, value)| (tr(scene.lang, *what), value.as_str()))
            .chain(
                info.extra
                    .iter()
                    .map(|(what, value)| (what.as_str(), value.as_str())),
            )
            .take((room / row_h.max(1)) as usize)
            .collect();
        let h = head_h + rows.len() as u32 * row_h + pad;
        if rows.len() >= info.rows.len() {
            let top = bottom - h;
            places_end = top;
            fill(pm, side.x, top, side.w, line, mix(bg, look.fg, 0.15));
            let clip = Rect {
                x: side.x,
                y: top,
                w: side.w,
                h,
            };
            let ix = side.x + pad;
            let iy = top + pad;
            if let Some(icon) = icons.get(
                info.path.parent().unwrap_or(Path::new("/")),
                &info.entry,
                icon_px,
                (look.fg, bg),
            ) {
                pm.draw_pixmap(
                    ix as i32,
                    iy as i32,
                    icon.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            let nx = ix + icon_px + pad;
            let st = style(look, lay.px, look.fg);
            let name = text.ellipsize(&info.name, &st, (side.x + side.w).saturating_sub(nx + pad));
            let ny = iy + icon_px.saturating_sub(lay.lh) / 2;
            text.draw(pm, &name, &st, nx as i32, ny as i32, clip);
            let mut y = top + head_h;
            let width = side.w.saturating_sub(2 * pad);
            for (what, value) in rows {
                let ls = style(look, small, muted);
                text.draw(pm, what, &ls, ix as i32, y as i32, clip);
                y += small_lh;
                let vs = style(look, small, look.fg);
                let value = text.ellipsize(value, &vs, width);
                text.draw(pm, &value, &vs, ix as i32, y as i32, clip);
                y += small_lh + dp(s, 4.0);
            }
        }
    }

    // The places: the one the active panel is in marked.
    let here = &scene.panels[scene.active].dir;
    let row_h = lay.row_h;
    let icon_px = dp(s, 16.0);
    let sep_h = dp(s, 9.0);
    let clip = Rect {
        x: side.x,
        y: side.y,
        w: side.w,
        h: places_end.saturating_sub(side.y),
    };
    let mut y = side.y + dp(s, 4.0);
    for (i, item) in scene.places.iter().enumerate() {
        let Some(item) = item else {
            if y + sep_h > places_end {
                break;
            }
            fill(
                pm,
                side.x + pad,
                y + sep_h / 2,
                side.w.saturating_sub(2 * pad),
                line,
                mix(bg, look.fg, 0.15),
            );
            y += sep_h;
            continue;
        };
        if y + row_h > places_end {
            break;
        }
        let r = Rect {
            x: side.x + dp(s, 4.0),
            y,
            w: side.w.saturating_sub(dp(s, 8.0)),
            h: row_h,
        };
        let current = matches!(&item.act, PopAct::Go(d) if d == here);
        let fg = if current {
            fill(pm, r.x, r.y, r.w, r.h, look.accent);
            on(look.accent)
        } else {
            if scene.place_hover == Some(i) {
                fill(pm, r.x, r.y, r.w, r.h, mix(bg, look.fg, 0.1));
            }
            look.fg
        };
        let mut x = r.x + pad;
        if let Some(icon) = item
            .icon
            .and_then(|n| icons.named(n, icon_px, (fg, if current { look.accent } else { bg })))
        {
            pm.draw_pixmap(
                x as i32,
                (y + row_h.saturating_sub(icon_px) / 2) as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        x += icon_px + pad;
        let mut right = r.x + r.w - pad;
        if !item.key.is_empty() {
            let ks = style(look, small, if current { fg } else { muted });
            let kw = text.measure(&item.key, &ks).0;
            right = right.saturating_sub(kw);
            let ky = y + row_h.saturating_sub(small_lh) / 2;
            text.draw(pm, &item.key, &ks, right as i32, ky as i32, clip);
            right = right.saturating_sub(dp(s, 6.0));
        }
        let st = style(look, lay.px, fg);
        let label = text.ellipsize(&item.label, &st, right.saturating_sub(x));
        let ty = y + row_h.saturating_sub(lay.lh) / 2;
        text.draw(pm, &label, &st, x as i32, ty as i32, clip);
        if item.enabled {
            geo.places.push((r, i));
        }
        y += row_h;
    }
}

/// A popup menu: the context menu of an entry, the drives and places.
fn draw_popup(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    popup: &Popup,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let st = style(look, lay.px, look.fg);
    let ks = style(look, lay.px * 0.86, look.fg);
    let pad = dp(s, 10.0);
    let has_icons = popup.items.iter().flatten().any(|it| it.icon.is_some());
    let icon_px = dp(s, 16.0);
    let gutter = if has_icons {
        icon_px + dp(s, 18.0)
    } else {
        pad + dp(s, 4.0)
    };
    let label_w = popup
        .items
        .iter()
        .flatten()
        .map(|it| text.measure(&it.label, &st).0)
        .max()
        .unwrap_or(0);
    let key_w = popup
        .items
        .iter()
        .flatten()
        .map(|it| text.measure(&it.key, &ks).0)
        .max()
        .unwrap_or(0);
    let sep_h = dp(s, 9.0);
    let item_h = lay.row_h;
    let w = (gutter + label_w + dp(s, 32.0) + key_w + pad).min(lay.w);
    let h = popup
        .items
        .iter()
        .map(|it| if it.is_some() { item_h } else { sep_h })
        .sum::<u32>()
        + dp(s, 8.0);
    // Inside the window, above the key bar when it would not fit below.
    let x = popup.at.0.min(lay.w.saturating_sub(w));
    let y = if popup.at.1 + h > lay.bar.y {
        popup.at.1.saturating_sub(h).max(lay.menu.h)
    } else {
        popup.at.1
    };
    let r = Rect { x, y, w, h };
    fill(
        pm,
        x + dp(s, 3.0),
        y + dp(s, 3.0),
        w,
        h,
        mix(look.bg, Color::rgb(0, 0, 0), 0.35),
    );
    fill(pm, x, y, w, h, look.bg);
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), mix(look.bg, look.fg, 0.25));
    geo.popup = Some(r);
    let muted = mix(look.fg, look.bg, 0.55);
    let mut iy = y + dp(s, 4.0);
    for (i, it) in popup.items.iter().enumerate() {
        let Some(it) = it else {
            fill(
                pm,
                x + pad,
                iy + sep_h / 2,
                w - 2 * pad,
                dp(s, 1.0).max(1),
                mix(look.bg, look.fg, 0.15),
            );
            iy += sep_h;
            continue;
        };
        let row = Rect {
            x: x + dp(s, 3.0),
            y: iy,
            w: w - dp(s, 6.0),
            h: item_h,
        };
        let mut fg = if it.enabled { look.fg } else { muted };
        let mut kfg = mix(fg, look.bg, 0.35);
        if popup.sel == Some(i) && it.enabled {
            fill(pm, row.x, row.y, row.w, row.h, look.accent);
            fg = on(look.accent);
            kfg = mix(fg, look.accent, 0.25);
        }
        if let Some(icon) = it.icon.and_then(|n| icons.named(n, icon_px, (fg, look.bg))) {
            pm.draw_pixmap(
                (x + pad) as i32,
                (iy + item_h.saturating_sub(icon.height()) / 2) as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let ty = (iy + item_h.saturating_sub(lay.lh) / 2) as i32;
        text.draw(
            pm,
            &it.label,
            &style(look, lay.px, fg),
            (x + gutter) as i32,
            ty,
            r,
        );
        let ks = style(look, lay.px * 0.86, kfg);
        let kw = text.measure(&it.key, &ks).0;
        let ky = (iy + item_h.saturating_sub(line_height(lay.px * 0.86)) / 2) as i32;
        text.draw(pm, &it.key, &ks, (x + w - pad - kw) as i32, ky, r);
        if it.enabled {
            geo.pops.push((row, i));
        }
        iy += item_h;
    }
}

/// What is dragged, for beside the pointer: the icon and name of the entry held, and how
/// many go with it when they are more. The top left corner is the pointer's place; the
/// label stands a little away from it, so it hides neither the pointer nor the row below.
pub fn drag_label(
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    s: f32,
    (dir, entry): (&Path, &Entry),
    count: usize,
) -> Option<Pixmap> {
    let px = look.font_px * s;
    let (pad, gap, line) = (dp(s, 8.0), dp(s, 6.0), dp(s, 1.0).max(1));
    let (left, top) = (dp(s, 14.0), dp(s, 10.0));
    let icon_px = dp(s, 16.0);
    let st = style(look, px, look.fg);
    let name = text.ellipsize(&entry.name, &st, dp(s, 260.0));
    let name_w = text.measure(&name, &st).0;
    let cs = style(look, px * 0.86, on(look.accent));
    let count = (count > 1).then(|| count.to_string());
    let count_w = count.as_ref().map_or(0, |c| text.measure(c, &cs).0 + 2 * gap);
    let h = line_height(px).max(icon_px) + 2 * dp(s, 4.0);
    let w = pad + icon_px + gap + name_w + pad + count_w;
    let mut pm = Pixmap::new(left + w, top + h)?;
    fill(&mut pm, left, top, w, h, look.bg);
    if let Some(icon) = icons.get(dir, entry, icon_px, (look.fg, look.bg)) {
        pm.draw_pixmap(
            (left + pad) as i32,
            (top + h.saturating_sub(icon.height()) / 2) as i32,
            icon.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    let clip = Rect {
        x: left,
        y: top,
        w,
        h,
    };
    let middle = |px: f32| (top + h.saturating_sub(line_height(px)) / 2) as i32;
    let x = (left + pad + icon_px + gap) as i32;
    text.draw(&mut pm, &name, &st, x, middle(px), clip);
    if let Some(count) = count {
        let x = left + w - count_w;
        fill(&mut pm, x, top, count_w, h, look.accent);
        text.draw(&mut pm, &count, &cs, (x + gap) as i32, middle(px * 0.86), clip);
    }
    outline(&mut pm, left, top, w, h, line, look.accent);
    Some(pm)
}

pub fn style<'a>(look: &'a Look, px: f32, color: Color) -> Style<'a> {
    Style {
        font: &look.font,
        px,
        color,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_panel(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    b: &PanelBox,
    scene: &Scene,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let panel = scene.panels[b.index];
    let active = scene.active == b.index;
    let pad = dp(s, 10.0);
    let muted = mix(look.fg, look.bg, 0.45);
    let clip = Rect {
        x: b.x,
        y: b.top_y,
        w: b.w,
        h: lay.bar.y - b.top_y,
    };
    fill(pm, b.x, b.tabs_y, b.w, lay.bar.y - b.tabs_y, look.bg);
    if lay.tab_h > 0 {
        draw_tabs(pm, text, look, lay, b, scene, geo);
    }

    // Title: the folder, in the accent color on the active panel.
    let (title_bg, title_fg) = if active {
        (look.accent, on(look.accent))
    } else {
        (mix(look.bg, look.fg, 0.08), look.fg)
    };
    fill(pm, b.x, b.top_y, b.w, lay.path_h, title_bg);
    match scene.path_edit.filter(|e| e.side == b.index) {
        Some(e) => draw_path_edit(pm, text, look, lay, b, e),
        None => {
            let path = shown_path(panel, scene.lang, scene.home);
            let st = style(look, lay.px, title_fg);
            let shown = text.ellipsize(&path, &st, b.w.saturating_sub(2 * pad));
            let ty = (b.top_y + lay.path_h.saturating_sub(lay.lh) / 2) as i32;
            text.draw(pm, &shown, &st, (b.x + pad) as i32, ty, clip);
            // The folders above this one go there with a click (in an archive the one it
            // is in too); not in the Trash, nor when the line had to be shortened.
            if shown == path && !panel.in_trash() {
                let mut parts = crumbs(&panel.dir, scene.home);
                if panel.arc.is_none() {
                    parts.pop();
                }
                for (start, end, dir) in parts {
                    let (Some(a), Some(z)) = (path.get(..start), path.get(..end)) else {
                        continue;
                    };
                    let x0 = b.x + pad + text.measure(a, &st).0;
                    let x1 = b.x + pad + text.measure(z, &st).0;
                    let r = Rect {
                        x: x0.saturating_sub(dp(s, 2.0)),
                        y: b.top_y,
                        w: x1 - x0 + dp(s, 4.0),
                        h: lay.path_h,
                    };
                    if scene.crumb.is_some_and(|(side, p)| side == b.index && p == dir) {
                        let uy = ty as u32 + lay.lh.saturating_sub(dp(s, 3.0));
                        fill(pm, x0, uy, x1 - x0, dp(s, 1.0).max(1), title_fg);
                    }
                    geo.crumbs.push((r, b.index, dir));
                }
            }
        }
    }

    // Column heads.
    let small = lay.px * 0.86;
    let hs = style(look, small, muted);
    let digit_w = text.measure("0", &style(look, lay.px, look.fg)).0.max(1);
    // A width dragged at a column's head, in characters, else `usual`.
    let width_of = |key: &str, usual: u32| {
        scene.widths.get(key).map_or(usual, |w| {
            digit_w * (*w).clamp(jantar_config::AMBER_WIDTH_MIN, jantar_config::AMBER_WIDTH_MAX)
        })
    };
    let size_w = width_of("size", text.measure("999,9 MB", &style(look, lay.px, look.fg)).0);
    let date_w = width_of(
        "date",
        text.measure("2026-12-31 23:59", &style(look, lay.px, look.fg)).0,
    );
    let show_size = scene.size_column;
    let shown_size_w = if show_size { size_w + dp(s, 12.0) } else { 0 };
    let right = b.x + b.w - pad;
    let date_x = right.saturating_sub(date_w);
    let icon_px = dp(s, 16.0);
    let name_x = b.x + pad + icon_px + dp(s, 8.0);
    // The names keep at least this much; Modified gives way first, and a column's line
    // is not dragged into it.
    let name_least = dp(s, 150.0);
    let show_date = scene.date_column
        && (date_x.saturating_sub(dp(s, 16.0) + shown_size_w)).saturating_sub(name_x) >= name_least;
    let size_right = if show_date { date_x - dp(s, 16.0) } else { right };
    // Plugins' columns between the name and the size, while the name keeps room; the
    // last ones give way first.
    let names_end = if show_size {
        size_right.saturating_sub(size_w + dp(s, 12.0))
    } else {
        size_right
    };
    let gap = dp(s, 12.0);
    let mut columns: Vec<(&crate::plugins::Column, u32)> = scene
        .plugins
        .shown()
        .iter()
        // Icons have no columns: the heads there are only to sort by.
        .filter(|_| b.grid.is_none())
        .map(|c| (c, width_of(&c.key, digit_w * c.width)))
        .collect();
    let taken = |cols: &[(&crate::plugins::Column, u32)]| cols.iter().map(|(_, w)| w + gap).sum::<u32>();
    while !columns.is_empty() && names_end.saturating_sub(taken(&columns)) < name_x + dp(s, 120.0) {
        columns.pop();
    }
    let columns_x = names_end.saturating_sub(taken(&columns));
    let mut placed = Vec::with_capacity(columns.len());
    let mut cx = columns_x;
    for (c, w) in columns {
        placed.push((c, cx + gap, w));
        cx += w + gap;
    }
    let name_w = columns_x.saturating_sub(name_x);
    let hy = (b.head_y + (b.rows_y - b.head_y).saturating_sub(line_height(small)) / 2) as i32;
    // The column sorted by carries an arrow (down: largest or newest first).
    let sort = panel.sort;
    let arrow = if sort.reverse { " ▼" } else { " ▲" };
    let head = |key: SortKey, msg: Msg| {
        let label = tr(scene.lang, msg);
        match (sort.key == key, key) {
            (true, _) => format!("{label}{arrow}"),
            (false, SortKey::Name) if sort.key == SortKey::Ext => format!("{label} (.*){arrow}"),
            _ => label.to_string(),
        }
    };
    let head_rect = |x0: u32, x1: u32| Rect {
        x: x0,
        y: b.head_y,
        w: x1.saturating_sub(x0),
        h: b.rows_y - b.head_y,
    };
    let name_head = head(SortKey::Name, Msg::Name);
    let accent_hs = style(look, small, look.accent);
    let pick = |k: SortKey| {
        if sort.key == k || (k == SortKey::Name && sort.key == SortKey::Ext) {
            &accent_hs
        } else {
            &hs
        }
    };
    text.draw(pm, &name_head, pick(SortKey::Name), name_x as i32, hy, clip);
    for (i, (c, x, w)) in placed.iter().enumerate() {
        let sorted = sort.key == SortKey::Plugin && panel.sort_column.as_deref() == Some(c.key.as_str());
        let (label, st) = if sorted {
            (format!("{}{arrow}", c.title), &accent_hs)
        } else {
            (c.title.clone(), &hs)
        };
        let label = text.ellipsize(&label, st, *w);
        text.draw(pm, &label, st, *x as i32, hy, clip);
        geo.columns
            .push((head_rect(x.saturating_sub(gap / 2), x + w + gap / 2), b.index, i));
    }
    // The lines before the columns of a set width: dragged, they change it, as far as
    // the names keep their room.
    let spare = name_w.saturating_sub(name_least);
    let edge = |key: &str, left: u32, right: u32, before: u32| {
        let half = dp(s, 4.0);
        Edge {
            rect: Rect {
                x: left.saturating_sub(before).saturating_sub(half),
                y: b.head_y,
                w: 2 * half,
                h: b.rows_y - b.head_y,
            },
            panel: b.index,
            key: key.to_string(),
            right,
            before,
            unit: digit_w,
            most: (right - left + spare) / digit_w,
        }
    };
    for (c, x, w) in &placed {
        geo.edges.push(edge(&c.key, *x, x + w, gap / 2));
    }
    let names_head_end = if show_size {
        let size_head = head(SortKey::Size, Msg::Size);
        let sw = text.measure(&size_head, &hs).0;
        let size_head = text.ellipsize(&size_head, pick(SortKey::Size), size_w);
        let shown_w = text.measure(&size_head, &hs).0;
        text.draw(
            pm,
            &size_head,
            pick(SortKey::Size),
            size_right.saturating_sub(shown_w) as i32,
            hy,
            clip,
        );
        let size_left = size_right.saturating_sub(size_w.max(sw.min(size_w)) + dp(s, 6.0));
        geo.heads.push((
            head_rect(size_left, size_right + dp(s, 8.0)),
            b.index,
            SortKey::Size,
        ));
        geo.edges.push(edge(
            "size",
            size_right.saturating_sub(size_w),
            size_right,
            dp(s, 6.0),
        ));
        size_left
    } else if show_date {
        date_x - dp(s, 6.0)
    } else {
        b.x + b.w
    };
    geo.heads
        .push((head_rect(b.x, names_head_end), b.index, SortKey::Name));
    if show_date {
        let date_head = head(SortKey::Date, Msg::Modified);
        let date_head = text.ellipsize(&date_head, pick(SortKey::Date), date_w);
        text.draw(pm, &date_head, pick(SortKey::Date), date_x as i32, hy, clip);
        geo.heads
            .push((head_rect(date_x - dp(s, 6.0), b.x + b.w), b.index, SortKey::Date));
        geo.edges.push(edge("date", date_x, right, dp(s, 8.0)));
    }
    // The lines themselves, where they are dragged; icons have no columns to set.
    if b.grid.is_none() {
        let inset = dp(s, 4.0);
        for e in geo.edges.iter().filter(|e| e.panel == b.index) {
            fill(
                pm,
                e.rect.x + e.rect.w / 2,
                e.rect.y + inset,
                dp(s, 1.0).max(1),
                e.rect.h.saturating_sub(2 * inset),
                mix(look.bg, look.fg, 0.25),
            );
        }
    }
    fill(
        pm,
        b.x + pad,
        b.rows_y - dp(s, 1.0).max(1),
        b.w - 2 * pad,
        dp(s, 1.0).max(1),
        mix(look.bg, look.fg, 0.12),
    );

    if let Some(g) = b.grid {
        // The columns' lines have nothing to set there.
        geo.edges.retain(|e| e.panel != b.index);
        draw_grid(pm, text, icons, look, lay, b, g, scene);
    }

    // Entries.
    let listed = if b.grid.is_some() { 0 } else { b.rows };
    let zebra = mix(look.bg, look.fg, 0.03);
    for (row, entry) in panel.entries.iter().enumerate().skip(panel.top).take(listed) {
        let y = b.rows_y + (row - panel.top) as u32 * lay.row_h;
        let cursor = row == panel.cursor;
        let marked = panel.marked.contains(&entry.name);
        if (row - panel.top) % 2 == 1 {
            fill(pm, b.x, y, b.w, lay.row_h, zebra);
        }
        if panel.starts_group(row) {
            let line = mix(look.bg, look.fg, 0.25);
            fill(pm, b.x + pad, y, b.w - 2 * pad, dp(s, 1.0).max(1), line);
        }
        let mut fg = if marked { look.accent } else { look.fg };
        let mut paper = look.bg;
        let mut sub = muted;
        if cursor && active {
            let c = if scene.dialog.is_some() {
                mix(look.bg, look.accent, 0.5)
            } else {
                look.accent
            };
            fill(pm, b.x + dp(s, 4.0), y, b.w - dp(s, 8.0), lay.row_h, c);
            fg = on(c);
            paper = c;
            sub = mix(fg, c, 0.25);
        } else if cursor {
            outline(
                pm,
                b.x + dp(s, 4.0),
                y,
                b.w - dp(s, 8.0),
                lay.row_h,
                dp(s, 1.0).max(1),
                look.accent,
            );
        }
        if scene.drop == Some((b.index, Some(row))) {
            outline(
                pm,
                b.x + dp(s, 4.0),
                y,
                b.w - dp(s, 8.0),
                lay.row_h,
                dp(s, 2.0).max(1),
                look.accent,
            );
        }
        if marked {
            let bar = if cursor && active { fg } else { look.accent };
            fill(
                pm,
                b.x + dp(s, 4.0),
                y + dp(s, 3.0),
                dp(s, 3.0),
                lay.row_h - dp(s, 6.0),
                bar,
            );
        }
        if let Some(icon) = icons.get(&panel.dir, entry, icon_px, (fg, paper)) {
            let iy = y + (lay.row_h.saturating_sub(icon.height())) / 2;
            pm.draw_pixmap(
                (b.x + pad) as i32,
                iy as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let ty = (y + (lay.row_h.saturating_sub(lay.lh)) / 2) as i32;
        let st = style(look, lay.px, fg);
        let name = if entry.link && !entry.is_parent() {
            format!("{} →", entry.name)
        } else {
            entry.name.clone()
        };
        let name = text.ellipsize(&name, &st, name_w);
        text.draw(pm, &name, &st, name_x as i32, ty, clip);
        if !entry.dir && panel.arc.is_none() && !placed.is_empty() {
            let path = panel.dir.join(&entry.name);
            let cs = style(look, lay.px, sub);
            for (c, x, w) in &placed {
                if let Some(cell) = scene.plugins.cell(&path, entry.mtime, &c.key) {
                    let cell = text.ellipsize(cell, &cs, *w);
                    text.draw(pm, &cell, &cs, *x as i32, ty, clip);
                }
            }
        }
        let ss = style(look, lay.px, sub);
        if show_size && (!entry.dir || panel.dir_size_known(&entry.name)) {
            let size = text.ellipsize(&tr::size(scene.lang, entry.size), &ss, size_w);
            let w = text.measure(&size, &ss).0;
            text.draw(pm, &size, &ss, size_right.saturating_sub(w) as i32, ty, clip);
        }
        // mtime 0: unknown (a folder only implied inside an archive).
        if show_date && !entry.is_parent() && entry.mtime != 0 {
            let when = text.ellipsize(&date(entry.mtime), &ss, date_w);
            text.draw(pm, &when, &ss, date_x as i32, ty, clip);
        }
    }

    if scene.drop == Some((b.index, None)) {
        let t = dp(s, 2.0).max(1);
        outline(pm, b.x, b.top_y, b.w, b.foot_y - b.top_y, t, look.accent);
    }

    // Footer: counts, marked, free space.
    fill(
        pm,
        b.x + pad,
        b.foot_y,
        b.w - 2 * pad,
        dp(s, 1.0).max(1),
        mix(look.bg, look.fg, 0.12),
    );
    let (dirs, files) = panel.counts();
    let lang = scene.lang;
    let mut foot = format!(
        // "label: n" needs no plural forms in any language.
        "{}: {dirs}, {}: {files}",
        tr(lang, Msg::Folders),
        tr(lang, Msg::Files)
    );
    if !panel.marked.is_empty() {
        foot += &format!(
            " · {}: {} ({})",
            tr(lang, Msg::Marked),
            panel.marked.len(),
            tr::size(lang, panel.marked_size())
        );
    }
    if let Some(free) = scene.free[b.index] {
        foot += &format!(" · {}: {}", tr(lang, Msg::Free), tr::size(lang, free));
    }
    let fs = style(look, small, muted);
    let foot = text.ellipsize(&foot, &fs, b.w.saturating_sub(2 * pad));
    let fy = (b.foot_y + (lay.bar.y - b.foot_y).saturating_sub(line_height(small)) / 2) as i32;
    let filtering = active && scene.filtering;
    let line = if let (true, Some(search)) = (active, scene.search) {
        // The quick search takes the footer: what was typed so far.
        Some((format!("{} {search}", tr(lang, Msg::Find)), true))
    } else if filtering || !panel.filter.is_empty() {
        // So does the filter: it must be seen that something is left out.
        Some((
            format!("{} {}", tr(lang, Msg::FilterLabel), panel.filter),
            filtering,
        ))
    } else {
        None
    };
    if let Some((line, typing)) = line {
        let top = b.foot_y + dp(s, 1.0).max(1);
        fill(
            pm,
            b.x,
            top,
            b.w,
            lay.bar.y - top,
            mix(look.bg, look.accent, 0.18),
        );
        let st = style(look, small, look.fg);
        text.draw(pm, &line, &st, (b.x + pad) as i32, fy, clip);
        let cw = text.measure(&line, &st).0;
        if typing {
            fill(
                pm,
                b.x + pad + cw + dp(s, 2.0),
                fy as u32,
                dp(s, 1.5).max(1),
                line_height(small),
                look.accent,
            );
        }
        if !panel.filter.is_empty() {
            // How many are shown, of how many.
            let shown = dirs + files;
            let of = format!("{shown} / {}", shown + panel.left_out());
            let w = text.measure(&of, &fs).0;
            if cw + w + 4 * pad < b.w {
                text.draw(pm, &of, &fs, (b.x + b.w - pad - w) as i32, fy, clip);
            }
        }
    } else {
        text.draw(pm, &foot, &fs, (b.x + pad) as i32, fy, clip);
    }
}

/// The entries as icons, or thumbnails, with names in two lines under them.
#[allow(clippy::too_many_arguments)]
fn draw_grid(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    b: &PanelBox,
    g: Grid,
    scene: &Scene,
) {
    let s = lay.s;
    let panel = scene.panels[b.index];
    let active = scene.active == b.index;
    let small = lay.px * GRID_TEXT;
    let small_lh = line_height(small);
    let shown = panel.entries.iter().enumerate().skip(panel.top);
    for (i, entry) in shown.take(b.rows * g.cols) {
        let at = (i - panel.top) as u32;
        let cols = g.cols as u32;
        let cell = Rect {
            x: b.x + at % cols * g.cell_w + dp(s, 2.0),
            y: b.rows_y + at / cols * g.cell_h + dp(s, 1.0),
            w: g.cell_w.saturating_sub(dp(s, 4.0)),
            h: g.cell_h.saturating_sub(dp(s, 2.0)),
        };
        let cursor = i == panel.cursor;
        let marked = panel.marked.contains(&entry.name);
        let mut fg = if marked { look.accent } else { look.fg };
        let mut paper = look.bg;
        if cursor && active {
            let c = if scene.dialog.is_some() {
                mix(look.bg, look.accent, 0.5)
            } else {
                look.accent
            };
            fill(pm, cell.x, cell.y, cell.w, cell.h, c);
            fg = on(c);
            paper = c;
        } else if marked {
            fill(
                pm,
                cell.x,
                cell.y,
                cell.w,
                cell.h,
                mix(look.bg, look.accent, 0.15),
            );
        }
        let dropped = scene.drop == Some((b.index, Some(i)));
        if dropped || (cursor && !active) {
            let t = dp(s, if dropped { 2.0 } else { 1.0 }).max(1);
            outline(pm, cell.x, cell.y, cell.w, cell.h, t, look.accent);
        }
        if marked {
            let bar = if cursor && active { fg } else { look.accent };
            let h = cell.h.saturating_sub(dp(s, 6.0));
            fill(pm, cell.x, cell.y + dp(s, 3.0), dp(s, 3.0), h, bar);
        }
        let thumb = scene.thumbs[b.index].filter(|_| !entry.dir).and_then(|t| {
            t.get(&thumbs::Key {
                path: panel.dir.join(&entry.name),
                mtime: entry.mtime,
                px: g.icon,
            })
        });
        let picture = match thumb {
            Some(t) => Some(t),
            None => icons.get(&panel.dir, entry, g.icon, (fg, paper)),
        };
        let top = cell.y + dp(s, 4.0);
        if let Some(p) = picture {
            pm.draw_pixmap(
                (cell.x + cell.w.saturating_sub(p.width()) / 2) as i32,
                (top + g.icon.saturating_sub(p.height()) / 2) as i32,
                p.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let name = if entry.link && !entry.is_parent() {
            format!("{} →", entry.name)
        } else {
            entry.name.clone()
        };
        let st = style(look, small, fg);
        let room = cell.w.saturating_sub(dp(s, 8.0));
        let mut ty = top + g.icon + dp(s, 3.0);
        for line in text.wrap(&name, &st, room, 2) {
            let w = text.measure(&line, &st).0;
            let tx = cell.x + cell.w.saturating_sub(w) / 2;
            text.draw(pm, &line, &st, tx as i32, ty as i32, cell);
            ty += small_lh;
        }
    }
}

/// The path line typed in: a field with the caret, the text scrolled to keep it in view.
fn draw_path_edit(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, b: &PanelBox, e: &PathEdit) {
    let s = lay.s;
    let pad = dp(s, 10.0);
    let inset = dp(s, 3.0);
    let field = Rect {
        x: b.x + inset,
        y: b.top_y + inset,
        w: b.w.saturating_sub(2 * inset),
        h: lay.path_h.saturating_sub(2 * inset),
    };
    let error = Color::rgb(0xd0, 0x3a, 0x3a);
    let edge = if e.bad { error } else { look.accent };
    fill(pm, field.x, field.y, field.w, field.h, look.bg);
    outline(pm, field.x, field.y, field.w, field.h, dp(s, 2.0).max(1), edge);
    let st = style(look, lay.px, if e.bad { error } else { look.fg });
    let room = field.w.saturating_sub(2 * (pad - inset)) as i32;
    let caret_x = text.measure(&e.text[..e.caret], &st).0 as i32;
    let full_w = text.measure(&e.text, &st).0 as i32;
    // Scrolled so that the caret stays in the field.
    let shift = (caret_x - room + dp(s, 2.0) as i32).max(0);
    let x0 = (b.x + pad) as i32 - shift;
    let ty = (b.top_y + lay.path_h.saturating_sub(lay.lh) / 2) as i32;
    let inner = Rect {
        x: field.x + dp(s, 2.0),
        y: field.y,
        w: field.w.saturating_sub(dp(s, 4.0)),
        h: field.h,
    };
    if e.all && !e.text.is_empty() {
        let sx = x0.max(inner.x as i32);
        let sw = (x0 + full_w).min((inner.x + inner.w) as i32) - sx;
        if sw > 0 {
            fill(
                pm,
                sx as u32,
                ty as u32,
                sw as u32,
                lay.lh,
                mix(look.bg, look.accent, 0.35),
            );
        }
    }
    text.draw(pm, &e.text, &st, x0, ty, inner);
    if !e.all {
        let cx = (x0 + caret_x).max(inner.x as i32) as u32;
        fill(pm, cx, ty as u32, dp(s, 1.5).max(1), lay.lh, look.fg);
    }
}

/// The folders offered for the path line, in a list under it.
#[allow(clippy::too_many_arguments)]
fn draw_suggestions(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    b: &PanelBox,
    e: &PathEdit,
    lang: Lang,
    geo: &mut Geometry,
) {
    let s = lay.s;
    let pad = dp(s, 10.0);
    let inset = dp(s, 3.0);
    let item_h = lay.row_h;
    if e.bad {
        // Enter found nothing there: said under the line.
        let (x, y) = (b.x + inset, b.top_y + lay.path_h);
        let st = style(look, lay.px, Color::rgb(0xd0, 0x3a, 0x3a));
        let msg = tr(lang, Msg::NoFolder);
        let w = (text.measure(msg, &st).0 + 2 * pad).min(b.w.saturating_sub(2 * inset));
        fill(pm, x, y, w, item_h, look.bg);
        outline(
            pm,
            x,
            y,
            w,
            item_h,
            dp(s, 1.0).max(1),
            mix(look.bg, look.fg, 0.25),
        );
        let r = Rect { x, y, w, h: item_h };
        let ty = (y + item_h.saturating_sub(lay.lh) / 2) as i32;
        text.draw(pm, msg, &st, (x + pad) as i32, ty, r);
        return;
    }
    if e.sugg.is_empty() {
        return;
    }
    let shown = e.sugg.len().min(pathbar::ROWS);
    let x = b.x + inset;
    let y = b.top_y + lay.path_h;
    let w = b.w.saturating_sub(2 * inset);
    let h = (shown as u32 * item_h + dp(s, 6.0)).min(lay.bar.y.saturating_sub(y));
    let r = Rect { x, y, w, h };
    fill(
        pm,
        x + dp(s, 3.0),
        y + dp(s, 3.0),
        w,
        h,
        mix(look.bg, Color::rgb(0, 0, 0), 0.35),
    );
    fill(pm, x, y, w, h, look.bg);
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), mix(look.bg, look.fg, 0.25));
    geo.sugg_box = Some(r);
    let icon_px = dp(s, 16.0);
    let muted = mix(look.fg, look.bg, 0.45);
    let mut iy = y + dp(s, 3.0);
    for i in e.top..(e.top + shown).min(e.sugg.len()) {
        let row = Rect {
            x: x + dp(s, 3.0),
            y: iy,
            w: w.saturating_sub(dp(s, 6.0)),
            h: item_h,
        };
        if iy + item_h > y + h {
            break;
        }
        let picked = e.sel == Some(i);
        let fg = if picked {
            fill(pm, row.x, row.y, row.w, row.h, look.accent);
            on(look.accent)
        } else {
            look.fg
        };
        let ink = (fg, if picked { look.accent } else { look.bg });
        // A folder gone to before has a clock instead of the folder.
        let recent = i < e.from_recent && icons.named("document-open-recent", icon_px, ink).is_some();
        let icon = icons.named(
            if recent { "document-open-recent" } else { "folder" },
            icon_px,
            ink,
        );
        if let Some(icon) = icon {
            pm.draw_pixmap(
                (x + pad) as i32,
                (iy + item_h.saturating_sub(icon.height()) / 2) as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        // The folder above in a dimmer colour, the name as it is.
        let full = e.sugg[i].trim_end_matches('/');
        let (head, name) = full.rsplit_once('/').map_or(("", full), |(h, n)| (h, n));
        let ty = (iy + item_h.saturating_sub(lay.lh) / 2) as i32;
        let tx = (x + pad + icon_px + dp(s, 8.0)) as i32;
        let st = style(look, lay.px, fg);
        let label = text.ellipsize(name, &st, w.saturating_sub(pad * 2 + icon_px + dp(s, 8.0)));
        text.draw(pm, &label, &st, tx, ty, r);
        let nw = text.measure(&label, &st).0 as i32;
        if !head.is_empty() {
            let hs = style(
                look,
                lay.px * 0.86,
                if picked { mix(fg, look.accent, 0.3) } else { muted },
            );
            let hy = (iy + item_h.saturating_sub(line_height(lay.px * 0.86)) / 2) as i32;
            let hint = format!("{head}/");
            let room = (x + w).saturating_sub(pad) as i32 - (tx + nw + dp(s, 12.0) as i32);
            if room > dp(s, 40.0) as i32 {
                let hint = text.ellipsize(&hint, &hs, room as u32);
                let hw = text.measure(&hint, &hs).0 as i32;
                text.draw(pm, &hint, &hs, (x + w - pad) as i32 - hw, hy, r);
            }
        }
        geo.sugg.push((row, i));
        iy += item_h;
    }
}

fn draw_bar(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, scene: &Scene) {
    let s = lay.s;
    let bar = lay.bar;
    let bg = mix(look.bg, look.fg, 0.07);
    fill(pm, 0, bar.y, bar.w, bar.h, bg);
    let ty = (bar.y + bar.h.saturating_sub(lay.lh) / 2) as i32;
    if let Some(job) = scene.job {
        // A running operation takes the bar: what, how far, Esc to stop.
        let what = match job.kind {
            Kind::Copy => Msg::Copying,
            Kind::Move => Msg::Moving,
            Kind::Trash => Msg::Trashing,
            Kind::Delete => Msg::Deleting,
            Kind::Extract => Msg::Extracting,
            Kind::Pack => Msg::Packing,
            Kind::Update => Msg::Updating,
            Kind::Split => Msg::Splitting,
            Kind::Join => Msg::Joining,
        };
        let p = &job.progress;
        let part = p.part();
        fill(
            pm,
            0,
            bar.y,
            (bar.w as f32 * part) as u32,
            bar.h,
            mix(bg, look.accent, 0.35),
        );
        let lang = scene.lang;
        let mut line = format!(
            "{} {}/{}: {}",
            tr(lang, what),
            (p.items_done + 1).min(p.items_total),
            p.items_total,
            p.name
        );
        if p.bytes_total > 0 {
            line += &format!(
                " · {} / {}",
                tr::size(lang, p.bytes_done),
                tr::size(lang, p.bytes_total)
            );
            if let Some(speed) = job.speed() {
                line += &format!(" · {}/s", tr::size(lang, speed));
            }
            if let Some(eta) = job.eta() {
                line += &format!(" · {}:{:02} {}", eta / 60, eta % 60, tr(lang, Msg::Left));
            }
        }
        line += "  (Esc)";
        let st = style(look, lay.px, look.fg);
        let line = text.ellipsize(&line, &st, bar.w.saturating_sub(dp(s, 20.0)));
        text.draw(pm, &line, &st, dp(s, 10.0) as i32, ty, bar);
        return;
    }
    let each = bar.w / KEYS.len() as u32;
    let in_trash = scene.panels[scene.active].in_trash();
    for (i, &(cmd, msg)) in KEYS.iter().enumerate() {
        let key = scene.keys.shown(cmd);
        // In the Trash F8 deletes for good.
        let msg = if cmd == Cmd::Trash && in_trash {
            Msg::DeleteForever
        } else {
            msg
        };
        let x = i as u32 * each;
        let cell = Rect {
            x,
            y: bar.y,
            w: each,
            h: bar.h,
        };
        if i > 0 {
            fill(
                pm,
                x,
                bar.y + dp(s, 6.0),
                dp(s, 1.0).max(1),
                bar.h - dp(s, 12.0),
                mix(bg, look.fg, 0.15),
            );
        }
        let ks = style(look, lay.px, look.accent);
        let kw = text.measure(&key, &ks).0;
        let kx = x + dp(s, 8.0);
        text.draw(pm, &key, &ks, kx as i32, ty, cell);
        let st = style(look, lay.px, look.fg);
        let label = text.ellipsize(tr(scene.lang, msg), &st, each.saturating_sub(kw + dp(s, 20.0)));
        text.draw(pm, &label, &st, (kx + kw + dp(s, 6.0)) as i32, ty, cell);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dialog(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    d: &Dialog,
    lang: Lang,
    geo: &mut Geometry,
) {
    let s = lay.s;
    // Dim what is behind.
    let full = Rect {
        x: 0,
        y: 0,
        w: lay.w,
        h: lay.h,
    };
    let mut shade = Paint::default();
    shade.set_color_rgba8(0, 0, 0, 90);
    if let Some(r) = tiny_skia::Rect::from_xywh(0.0, 0.0, lay.w as f32, lay.h as f32) {
        pm.fill_rect(r, &shade, Transform::identity(), None);
    }
    let pad = dp(s, 16.0);
    let icon_px = dp(s, 48.0);
    let icon_room = if d.icon.is_some() {
        icon_px + dp(s, 14.0)
    } else {
        0
    };
    let w = lay
        .w
        .saturating_sub(dp(s, 40.0))
        .min(dp(s, if d.wide { 940.0 } else { 600.0 }));
    let inner = w.saturating_sub(2 * pad);
    let text_w = inner.saturating_sub(icon_room);
    let st = style(look, lay.px, look.fg);
    let bold = style(look, lay.px * 1.08, look.fg);
    let muted = mix(look.fg, look.bg, 0.4);
    let small = lay.px * 0.86;
    let ss = style(look, small, muted);
    let lines: Vec<String> = text.wrap(&d.prompt, &bold, text_w, 3);
    let title_lh = line_height(lay.px * 1.08);
    // A line with a tab is two columns: the key (or label), then the text.
    let col = d
        .lines
        .iter()
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, _)| text.measure(k, &st).0)
        .max()
        .map_or(0, |w| w + dp(s, 16.0));
    let line_h = lay.lh + dp(s, 12.0);
    let form_row = line_h + dp(s, 6.0);
    let field_h = match &d.form {
        Some(f) => dp(s, 8.0) + form_row * f.rows.len() as u32,
        None if d.input.is_some() => line_h,
        None => 0,
    };
    let btn_h = lay.lh + dp(s, 12.0);
    let row_h = lay.lh + dp(s, 10.0);
    let list_h = if d.choices.is_some() {
        dp(s, 8.0) + row_h * d.choices.as_ref().map_or(0, |c| c.shown) as u32 + 2
    } else {
        0
    };
    let foot_h = if !d.buttons.is_empty() || d.check.is_some() {
        btn_h
    } else {
        line_height(small)
    };
    let fixed =
        pad * 2 + title_lh * lines.len() as u32 + dp(s, 8.0) + field_h + list_h + dp(s, 14.0) + foot_h;
    let room = (lay.h * 9 / 10).saturating_sub(fixed) / lay.lh.max(1);
    // A wide dialog puts its lines in two columns, the first filled first.
    let cols: usize = if d.wide { 2 } else { 1 };
    let per_col = d.lines.len().div_ceil(cols).min(room as usize);
    let extra: Vec<&String> = d.lines.iter().take(per_col * cols).collect();
    let col_w = text_w / cols as u32;
    let body_h = (title_lh * lines.len() as u32 + dp(s, 8.0) + lay.lh * per_col as u32)
        .max(if d.icon.is_some() { icon_px } else { 0 });
    let h = pad * 2 + body_h + field_h + list_h + dp(s, 14.0) + foot_h;
    let x = (lay.w - w) / 2;
    let y = lay.h.saturating_sub(h) / 3;
    fill(pm, x, y, w, h, look.bg);
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), look.accent);
    fill(pm, x, y, w, dp(s, 3.0), look.accent);
    geo.dialog = Some(Rect { x, y, w, h });
    if let Some(icon) = d.icon.and_then(|n| icons.named(n, icon_px, (look.fg, look.bg))) {
        pm.draw_pixmap(
            (x + pad) as i32,
            (y + pad) as i32,
            icon.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    let tx = x + pad + icon_room;
    let mut ty = y + pad;
    for l in &lines {
        text.draw(pm, l, &bold, tx as i32, ty as i32, full);
        ty += title_lh;
    }
    ty += dp(s, 8.0);
    let lines_y = ty;
    for (i, l) in extra.iter().enumerate() {
        let lx = tx + (i / per_col.max(1)) as u32 * col_w;
        let ly = lines_y + (i % per_col.max(1)) as u32 * lay.lh;
        let room = col_w.saturating_sub(if cols > 1 { dp(s, 16.0) } else { 0 });
        if let Some((k, v)) = l.split_once('\t') {
            let ks = style(look, lay.px, look.accent);
            text.draw(pm, k, &ks, lx as i32, ly as i32, full);
            let v = text.ellipsize(v, &st, room.saturating_sub(col));
            text.draw(pm, &v, &st, (lx + col) as i32, ly as i32, full);
        } else {
            let v = text.ellipsize(l, &st, room);
            // A checksum's verdict must not be missed.
            let color = match l.chars().next() {
                Some('✓') => Color::rgb(0x2e, 0x9e, 0x4f),
                Some('✗') => Color::rgb(0xd0, 0x3a, 0x3a),
                _ => muted,
            };
            text.draw(pm, &v, &style(look, lay.px, color), lx as i32, ly as i32, full);
        }
    }
    ty = lines_y + per_col as u32 * lay.lh;
    ty = ty.max(y + pad + body_h);
    if let Some(input) = &d.input {
        let r = Rect {
            x: x + pad,
            y: ty,
            w: inner,
            h: line_h,
        };
        let stops = draw_field(pm, text, look, lay, r, input, Some(d.caret()), d.secret);
        geo.field = Some((r, stops));
        ty += field_h;
    }
    if let Some(form) = &d.form {
        let top = ty + dp(s, 8.0);
        draw_form(pm, text, look, lay, form, (x + pad, top, inner, line_h), geo);
        ty += field_h;
    }
    if let Some(choices) = &d.choices {
        ty += dp(s, 8.0);
        draw_choices(
            pm,
            text,
            icons,
            look,
            lay,
            choices,
            (x + pad, ty, inner, list_h - dp(s, 8.0)),
            geo,
        );
        ty += list_h - dp(s, 8.0);
    }
    ty += dp(s, 14.0);
    if d.buttons.is_empty() && d.check.is_none() {
        text.draw(pm, tr_keys(d, lang), &ss, (x + pad) as i32, ty as i32, full);
        return;
    }
    // Buttons from the right, the first one leftmost; the check box on the left.
    let bpad = dp(s, 14.0);
    let widths: Vec<u32> = d
        .buttons
        .iter()
        .map(|(l, _)| (text.measure(l, &st).0 + 2 * bpad).max(dp(s, 84.0)))
        .collect();
    let gap = dp(s, 8.0);
    let total: u32 = widths.iter().sum::<u32>() + gap * widths.len().saturating_sub(1) as u32;
    let mut bx = (x + w).saturating_sub(pad + total);
    for (i, ((label, press), bw)) in d.buttons.iter().zip(&widths).enumerate() {
        let r = Rect {
            x: bx,
            y: ty,
            w: *bw,
            h: btn_h,
        };
        let focused = i == d.focus;
        let (bg, fg) = if focused {
            (look.accent, on(look.accent))
        } else {
            (mix(look.bg, look.fg, 0.08), look.fg)
        };
        fill(pm, r.x, r.y, r.w, r.h, bg);
        if !focused {
            let edge = if *press == Press::Cancel {
                mix(look.bg, look.fg, 0.2)
            } else {
                mix(look.bg, look.accent, 0.6)
            };
            outline(pm, r.x, r.y, r.w, r.h, dp(s, 1.0).max(1), edge);
        }
        let bst = style(look, lay.px, fg);
        let lw = text.measure(label, &bst).0;
        text.draw(
            pm,
            label,
            &bst,
            (r.x + (r.w.saturating_sub(lw)) / 2) as i32,
            (r.y + (btn_h - lay.lh) / 2) as i32,
            full,
        );
        geo.buttons.push(r);
        bx += bw + gap;
    }
    if let Some((label, on_)) = &d.check {
        let mut r = Rect {
            x: x + pad,
            y: ty,
            w: inner,
            h: btn_h,
        };
        let used = draw_tick(pm, text, look, lay, r, *on_);
        r.w = used + text.measure(label, &st).0;
        let ly = (ty + (btn_h - lay.lh) / 2) as i32;
        text.draw(pm, label, &st, (r.x + used) as i32, ly, full);
        geo.check = Some(r);
    }
}

/// A line to type in the box `r`: the caret (when it is typed in), and the places for it
/// (x, byte).
#[allow(clippy::too_many_arguments)]
fn draw_field(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    lay: &Layout,
    r: Rect,
    input: &str,
    caret: Option<usize>,
    secret: bool,
) -> Stops {
    let s = lay.s;
    let st = style(look, lay.px, look.fg);
    fill(pm, r.x, r.y, r.w, r.h, mix(look.bg, look.fg, 0.07));
    let edge = mix(look.bg, look.fg, 0.25);
    outline(pm, r.x, r.y, r.w, r.h, dp(s, 1.0).max(1), edge);
    let fpad = dp(s, 8.0);
    let room = r.w.saturating_sub(2 * fpad + dp(s, 2.0)) as i32;
    // A password shows a dot for each character; the places for the caret are the
    // line's own bytes either way.
    let mut shown = String::new();
    let mut stops = Vec::new();
    let mut caret_x = 0;
    for (b, c) in input.char_indices().chain(std::iter::once((input.len(), '\0'))) {
        let w = text.measure(&shown, &st).0 as i32;
        stops.push((w, b));
        if Some(b) == caret {
            caret_x = w;
        }
        if b < input.len() {
            shown.push(if secret { '•' } else { c });
        }
    }
    // Scrolled so that the caret stays in the field.
    let shift = (caret_x - room).max(0);
    let clip = Rect {
        x: r.x + dp(s, 2.0),
        y: r.y,
        w: r.w.saturating_sub(dp(s, 4.0)),
        h: r.h,
    };
    let ix = (r.x + fpad) as i32 - shift;
    let iy = r.y + r.h.saturating_sub(lay.lh) / 2;
    text.draw(pm, &shown, &st, ix, iy as i32, clip);
    if caret.is_some() {
        let cx = (ix + caret_x + dp(s, 1.0) as i32).max(clip.x as i32) as u32;
        fill(pm, cx, iy, dp(s, 1.5).max(1), lay.lh, look.accent);
    }
    stops.into_iter().map(|(w, b)| (ix + w, b)).collect()
}

/// The rows of a form from (`x`, `y`), `w` wide and `h` high each: labels on the left,
/// what to fill in on the right, the row being filled in outlined.
fn draw_form(
    pm: &mut Pixmap,
    text: &mut Text,
    look: &Look,
    lay: &Layout,
    form: &crate::dialog::Form,
    (x, y, w, h): (u32, u32, u32, u32),
    geo: &mut Geometry,
) {
    let s = lay.s;
    let st = style(look, lay.px, look.fg);
    let labels = form.rows.iter().filter_map(|r| match r {
        Row::Line { label, .. } | Row::Pick { label, .. } => Some(label),
        Row::Tick { .. } => None,
    });
    let label_w = labels
        .map(|l| text.measure(l, &st).0)
        .max()
        .unwrap_or(0)
        .min(w * 2 / 5);
    let left = label_w + dp(s, 12.0);
    for (i, row) in form.rows.iter().enumerate() {
        let r = Rect {
            x: x + left,
            y: y + i as u32 * (h + dp(s, 6.0)),
            w: w.saturating_sub(left),
            h,
        };
        let here = i == form.at;
        let ty = (r.y + h.saturating_sub(lay.lh) / 2) as i32;
        let whole = Rect { x, w, ..r };
        if let Row::Line { label, .. } | Row::Pick { label, .. } = row {
            let label = text.ellipsize(label, &st, label_w);
            text.draw(pm, &label, &st, x as i32, ty, whole);
        }
        let mut stops = Vec::new();
        match row {
            Row::Line {
                text: line, caret, ..
            } => {
                let caret = here.then(|| caret_in(line, *caret));
                stops = draw_field(pm, text, look, lay, r, line, caret, false);
            }
            Row::Pick { options, at, .. } => {
                fill(pm, r.x, r.y, r.w, r.h, mix(look.bg, look.fg, 0.07));
                let arrows = style(look, lay.px, look.accent);
                let aw = text.measure("›", &arrows).0;
                let pad = dp(s, 8.0);
                text.draw(pm, "‹", &arrows, (r.x + pad) as i32, ty, r);
                text.draw(
                    pm,
                    "›",
                    &arrows,
                    (r.x + r.w).saturating_sub(pad + aw) as i32,
                    ty,
                    r,
                );
                let room = r.w.saturating_sub(2 * (2 * pad + aw));
                let value = text.ellipsize(options.get(*at).map_or("", String::as_str), &st, room);
                text.draw(pm, &value, &st, (r.x + 2 * pad + aw) as i32, ty, r);
            }
            Row::Tick { label, on } => {
                let used = draw_tick(pm, text, look, lay, r, *on);
                let room = r.w.saturating_sub(used);
                let label = text.ellipsize(label, &st, room);
                text.draw(pm, &label, &st, (r.x + used) as i32, ty, r);
            }
        }
        if here {
            let grow = if matches!(row, Row::Tick { .. }) {
                dp(s, 4.0)
            } else {
                0
            };
            let bx = r.x - grow.min(r.x);
            outline(pm, bx, r.y, r.w + grow, r.h, dp(s, 1.5).max(1), look.accent);
        }
        geo.rows.push((r, i, stops));
    }
}

/// A check box at the left of `r`; the room it takes with the space after it.
fn draw_tick(pm: &mut Pixmap, text: &mut Text, look: &Look, lay: &Layout, r: Rect, on_: bool) -> u32 {
    let s = lay.s;
    let px = dp(s, 16.0);
    let y = r.y + r.h.saturating_sub(px) / 2;
    fill(pm, r.x, y, px, px, if on_ { look.accent } else { look.bg });
    outline(pm, r.x, y, px, px, dp(s, 1.5).max(1), look.accent);
    if on_ {
        let cs = style(look, lay.px * 0.9, on(look.accent));
        let cw = text.measure("✓", &cs).0;
        text.draw(
            pm,
            "✓",
            &cs,
            (r.x + px.saturating_sub(cw) / 2) as i32,
            (y + px / 2) as i32 - (line_height(lay.px * 0.9) / 2) as i32,
            r,
        );
    }
    px + dp(s, 8.0)
}

/// The dialog's list in the box `(x, y, w, h)`: an icon, the name and a dimmed note on
/// each line, the picked one in the accent colour.
#[allow(clippy::too_many_arguments)]
fn draw_choices(
    pm: &mut Pixmap,
    text: &mut Text,
    icons: &mut IconCache,
    look: &Look,
    lay: &Layout,
    choices: &crate::dialog::Choices,
    (x, y, w, h): (u32, u32, u32, u32),
    geo: &mut Geometry,
) {
    let s = lay.s;
    fill(pm, x, y, w, h, mix(look.bg, look.fg, 0.04));
    outline(pm, x, y, w, h, dp(s, 1.0).max(1), mix(look.bg, look.fg, 0.25));
    let row_h = lay.lh + dp(s, 10.0);
    let icon_px = lay.lh.max(dp(s, 16.0));
    let clip = Rect { x, y, w, h };
    let shown = choices
        .rows
        .iter()
        .enumerate()
        .skip(choices.top)
        .take(choices.shown);
    for (n, (i, c)) in shown.enumerate() {
        let r = Rect {
            x: x + 1,
            y: y + 1 + n as u32 * row_h,
            w: w.saturating_sub(2),
            h: row_h,
        };
        let picked = choices.sel == Some(i);
        let fg = if picked {
            fill(pm, r.x, r.y, r.w, r.h, look.accent);
            on(look.accent)
        } else {
            look.fg
        };
        let mut tx = r.x + dp(s, 8.0);
        if !c.lead.is_empty() {
            let ls = style(look, lay.px * 1.1, if picked { fg } else { look.accent });
            let lw = text.measure(&c.lead, &ls).0;
            let ly = (r.y + (row_h.saturating_sub(line_height(lay.px * 1.1))) / 2) as i32;
            let lx = tx + icon_px.saturating_sub(lw) / 2;
            text.draw(pm, &c.lead, &ls, lx as i32, ly, clip);
        } else if !c.icon.is_empty()
            && let Some(icon) =
                icons.named(&c.icon, icon_px, (fg, if picked { look.accent } else { look.bg }))
        {
            pm.draw_pixmap(
                tx as i32,
                (r.y + (row_h - icon_px) / 2) as i32,
                icon.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        tx += icon_px + dp(s, 10.0);
        let st = style(look, lay.px, fg);
        let ty = (r.y + (row_h - lay.lh) / 2) as i32;
        let room = (r.x + r.w).saturating_sub(tx + dp(s, 8.0));
        let name = text.ellipsize(&c.name, &st, room);
        text.draw(pm, &name, &st, tx as i32, ty, clip);
        if !c.note.is_empty() {
            let nw = text.measure(&name, &st).0 + dp(s, 10.0);
            let ns = style(
                look,
                lay.px * 0.86,
                mix(fg, if picked { look.accent } else { look.bg }, 0.35),
            );
            let note = text.ellipsize(&c.note, &ns, room.saturating_sub(nw));
            let ny = ty + (lay.lh.saturating_sub(line_height(lay.px * 0.86)) / 2) as i32;
            text.draw(pm, &note, &ns, (tx + nw) as i32, ny, clip);
        }
        geo.choices.push((r, i));
    }
}

fn tr_keys(d: &Dialog, lang: Lang) -> &'static str {
    if d.action == crate::dialog::Action::Close {
        "Enter / Esc"
    } else {
        tr(lang, Msg::Keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_a_path_line() {
        let home = Path::new("/home/ola");
        let names = |p: &str, h: Option<&Path>| {
            let shown = home_path(Path::new(p), h);
            crumbs(Path::new(p), h)
                .into_iter()
                .map(|(a, z, dir)| format!("{}={}", &shown[a..z], dir.display()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("/home/ola/Dokumenty/Umowy", Some(home)),
            [
                "~=/home/ola",
                "Dokumenty=/home/ola/Dokumenty",
                "Umowy=/home/ola/Dokumenty/Umowy"
            ]
        );
        assert_eq!(names("/home/ola", Some(home)), ["~=/home/ola"]);
        assert_eq!(
            names("/usr/share/łąka", Some(home)),
            ["/=/", "usr=/usr", "share=/usr/share", "łąka=/usr/share/łąka"]
        );
        assert_eq!(names("/", None), ["/=/"]);
        // A server's folder: its address, then the folders under it.
        let roots = [(
            PathBuf::from("/run/user/1/jantar/servers/nas"),
            "sftp://nas/srv".to_owned(),
        )];
        let p = Path::new("/run/user/1/jantar/servers/nas/foto/2024");
        let shown = shown_in(p, Some(home), &roots);
        assert_eq!(shown, "sftp://nas/srv/foto/2024");
        let parts: Vec<String> = crumbs_in(p, Some(home), &roots)
            .into_iter()
            .map(|(a, z, dir)| format!("{}={}", &shown[a..z], dir.display()))
            .collect();
        assert_eq!(
            parts,
            [
                "sftp://nas/srv=/run/user/1/jantar/servers/nas",
                "foto=/run/user/1/jantar/servers/nas/foto",
                "2024=/run/user/1/jantar/servers/nas/foto/2024"
            ]
        );
        assert_eq!(
            home_only(p, Some(home)),
            "/run/user/1/jantar/servers/nas/foto/2024"
        );
    }

    #[test]
    fn hits() {
        let lay = Layout::new(1000, 600, 1.0, 14.0, &[0, 1], false, 0.5, None);
        assert_eq!(lay.panels.len(), 2);
        let p1 = lay.panels[1];
        assert_eq!(
            lay.hit(p1.x as i32 + 5, p1.rows_y as i32 + 1),
            Hit::Row { panel: 1, row: 0 }
        );
        assert_eq!(
            lay.hit(5, (lay.panels[0].rows_y + lay.row_h * 2 + 1) as i32),
            Hit::Row { panel: 0, row: 2 }
        );
        assert_eq!(lay.hit(5, lay.menu.h as i32 + 2), Hit::Path(0));
        assert_eq!(lay.hit(5, lay.panels[0].head_y as i32 + 2), Hit::Panel(0));
        assert_eq!(lay.hit(lay.panels[0].w as i32, 300), Hit::Divider);
        assert_eq!(lay.hit(1, lay.bar.y as i32 + 2), Hit::Key(Cmd::Keys));
        assert_eq!(lay.hit(5, 3), Hit::Menu);
        assert_eq!(lay.hit(999, lay.bar.y as i32 + 2), Hit::Key(Cmd::Menu));
        let wide = Layout::new(1000, 600, 1.0, 14.0, &[0, 1], false, 0.7, None);
        assert_eq!(
            (wide.panels[0].w, wide.panels[1].x, wide.panels[1].w),
            (699, 700, 300)
        );
        let narrow = Layout::new(1000, 600, 1.0, 14.0, &[0, 1], false, 0.01, None);
        assert_eq!(narrow.panels[0].w, (999.0 * SPLIT_MIN).round() as u32);
        let one = Layout::new(1000, 600, 1.0, 14.0, &[1], true, 0.7, None);
        assert_eq!(one.panels[0].w, 1000);
        assert!(one.divider.is_none());
        assert_eq!(one.hit(900, one.panels[0].head_y as i32 + 2), Hit::Panel(1));
        assert!(one.tab_h > 0 && one.panels[0].top_y == one.menu.h + one.tab_h);
    }

    #[test]
    fn hits_among_icons() {
        let mut lay = Layout::new(1000, 600, 1.0, 14.0, &[0, 1], false, 0.5, None);
        let list = lay.panels[0].rows;
        lay.set_grid(1, 96);
        assert_eq!((lay.rows_of(0), lay.panels[0].grid), (list, None));
        let p = lay.panels[1];
        let g = p.grid.expect("a grid");
        assert_eq!(g.cols, 4);
        assert!(lay.rows_of(1) == p.rows && p.rows >= 2);
        assert!(p.rows_y + p.rows as u32 * g.cell_h <= p.foot_y);
        let at = |col: u32, row: u32| {
            lay.hit(
                (p.x + col * g.cell_w + 9) as i32,
                (p.rows_y + row * g.cell_h + 3) as i32,
            )
        };
        assert_eq!(at(2, 1), Hit::Row { panel: 1, row: 6 });
        assert_eq!(at(0, 0), Hit::Row { panel: 1, row: 0 });
        assert_eq!(lay.hit((p.x + 9) as i32, p.head_y as i32 + 1), Hit::Panel(1));
        // The other panel is a list still.
        let row = lay.hit(5, (p.rows_y + lay.row_h * 3 + 1) as i32);
        assert_eq!(row, Hit::Row { panel: 0, row: 3 });
    }

    #[test]
    fn the_sidebar_moves_the_panels_right() {
        let lay = Layout::new(1000, 600, 1.0, 14.0, &[0, 1], false, 0.5, Some(SIDEBAR_W));
        let side = lay.side.expect("a sidebar");
        assert_eq!((side.x, side.w), (0, SIDEBAR_W as u32));
        assert_eq!(lay.panels[0].x, side.w + 1);
        assert_eq!(lay.panels[1].x + lay.panels[1].w, 1000);
        assert_eq!(lay.hit(10, lay.panels[0].head_y as i32), Hit::Side);
        // The line between the panels is in the middle of what they share.
        let d = lay.divider.expect("a divider");
        let middle = lay.area_x + lay.area_w / 2;
        assert!(d.x < middle && middle < d.x + d.w);
        // The line right of it is dragged; the places next to it are still the sidebar's.
        assert_eq!(lay.hit(side.w as i32, 300), Hit::SideEdge);
        assert_eq!(lay.hit(side.w as i32 - 5, 300), Hit::Side);
        assert_ne!(lay.hit(side.w as i32 + 5, 300), Hit::SideEdge);
        // Its width follows the scale and keeps within its bounds.
        let side_w = |w: u32, s: f32, width: f32| {
            let lay = Layout::new(w, 900, s, 14.0, &[0, 1], false, 0.5, Some(width));
            lay.side.expect("a sidebar").w
        };
        assert_eq!(side_w(1000, 1.0, 300.0), 300);
        assert_eq!(side_w(2000, 2.0, 300.0), 600);
        assert_eq!(side_w(1000, 1.0, 5.0), SIDEBAR_MIN as u32);
        assert_eq!(side_w(1000, 1.0, 900.0), 400);
        // A narrow window has no room for it.
        let narrow = Layout::new(600, 600, 1.0, 14.0, &[0, 1], false, 0.5, Some(SIDEBAR_W));
        assert!(narrow.side.is_none());
        assert_eq!(narrow.panels[0].x, 0);
    }

    #[test]
    fn a_column_edge_gives_widths_in_characters() {
        let e = Edge {
            rect: Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            panel: 0,
            key: "size".into(),
            right: 500,
            before: 6,
            unit: 10,
            most: 40,
        };
        // The line where it is: 100 px, 10 characters.
        assert_eq!(e.width_at(394), 10);
        assert_eq!(e.width_at(300), 19);
        // Never narrower or wider than the bounds.
        assert_eq!(e.width_at(490), jantar_config::AMBER_WIDTH_MIN);
        // Nor wider than the names allow.
        assert_eq!(e.width_at(-5000), 40);
        let roomy = Edge { most: 1000, ..e };
        assert_eq!(roomy.width_at(-5000), jantar_config::AMBER_WIDTH_MAX);
    }
}
