//! The application menu (stage 4): an xdg_popup with a grab on the panel, next to the
//! launcher button. The compositor closes it on a click elsewhere and gives it the
//! keyboard while it is open.
//!
//! Layout (logical px): a search field on top, categories on the left, applications
//! on the right. Typing searches all applications, the open windows and, a moment later,
//! the files in the home folder, and a calculation shows its result; arrows, Page Up/Down, Enter and Esc
//! work as in other menus. Below the categories: lock, sleep, log out, restart and power
//! off; the last three ask first, in place of the application list.

use std::collections::HashMap;

use jantar_config::{Color, Edge, Theme};
use jantar_ui::{Rect, Style, Text};
use jantar_xdg::apps::{self, App, Category};
use jantar_xdg::icons::Icons;
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_seat::WlSeat, wl_shm::Format, wl_surface::WlSurface},
        },
        protocols::{
            wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
            xdg::shell::client::xdg_positioner::{Anchor, ConstraintAdjustment, Gravity},
        },
    },
    seat::keyboard::{KeyEvent, Keysym},
    shell::{
        wlr_layer::LayerSurface,
        xdg::{XdgPositioner, popup::Popup},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

use crate::filesearch::{Answer, Finder, Found};
use crate::render;
use crate::scale::SurfaceScale;
use crate::session::Action;
use crate::shell::{Globals, Shell};
use crate::tr::{self, Lang, Msg};

/// Popup size and parts (logical px).
const WIDTH: u32 = 640;
const HEIGHT: u32 = 520;
const PAD: u32 = 12;
const SEARCH_H: u32 = 36;
const CATS_W: u32 = 168;
const CAT_H: u32 = 32;
const ROW_H: u32 = 44;
const ICON: u32 = 32;
/// The name of the session button under the pointer, above the buttons.
const LABEL_H: u32 = 24;
/// The confirmation's buttons.
const ASK_W: u32 = 150;
const ASK_H: u32 = 36;
/// Rows moved by one wheel step.
const WHEEL_ROWS: usize = 3;

/// What the shell should do after an event on the menu.
pub enum Event {
    Launch(App),
    /// Switch to the open window with this key.
    Window(u64),
    /// Put this text (a calculation's result) on the clipboard.
    Copy(String),
    /// Open this file or folder.
    File(std::path::PathBuf),
    /// The menu of application `App` at this place of the popup (pin, unpin).
    ItemMenu(App, (f64, f64)),
    /// Lock, sleep, log out, restart or power off (asked and confirmed already).
    Session(Action),
    Close,
}

/// An open window the search can find.
pub struct OpenWindow {
    pub key: u64,
    pub title: String,
    /// Its application's name.
    pub app: String,
    pub icon: Option<std::path::PathBuf>,
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// Index into `apps`.
    App(usize),
    /// Index into `windows`.
    Window(usize),
    /// A calculation's result.
    Sum(String),
    /// Index into `files`.
    File(usize),
}

/// At most this many windows among the results, after the best application: Enter does
/// what it did before there were windows here.
const MAX_WINDOWS: usize = 5;
/// How the keys of the files' icons start in `images`.
const FILE_ID: &str = "file/";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    None,
    Category(usize),
    Row(usize),
    /// A session button at the bottom of the category column (index into `Action::ALL`).
    Session(usize),
    /// The confirmation's buttons.
    Confirm,
    Cancel,
}

/// Where the popup opens: the panel surface and the launcher button on it.
pub struct Placement<'a> {
    pub parent: &'a LayerSurface,
    pub output: u32,
    /// The launcher widget on the panel (logical px of the panel surface).
    pub anchor: (f64, f64, f64, f64),
    pub edge: Edge,
    pub seat: &'a WlSeat,
    pub serial: u32,
    pub scale120: u32,
}

pub struct AppMenu {
    popup: Popup,
    pub output: u32,
    size: (u32, u32),
    scale: SurfaceScale,
    pool: Option<SlotPool>,
    format: Format,
    configured: bool,
    lang: Lang,
    apps: Vec<App>,
    windows: Vec<OpenWindow>,
    /// None: the file search is off.
    finder: Option<Finder>,
    /// The number of the last file search; older answers are dropped.
    search: u64,
    files: Vec<Found>,
    /// Categories that have applications (None: all).
    categories: Vec<Option<Category>>,
    category: usize,
    query: String,
    /// What the list shows now.
    shown: Vec<Row>,
    selected: usize,
    /// First visible row.
    scroll: usize,
    hover: Hover,
    /// The session action waiting for confirmation (shown instead of the list).
    confirm: Option<Action>,
    /// Icon images by desktop file ID (or a window's key) at the current device size.
    images: HashMap<String, Option<Pixmap>>,
}

impl AppMenu {
    pub fn open(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        apps: Vec<App>,
        windows: Vec<OpenWindow>,
        finder: Option<Finder>,
        lang: Lang,
    ) -> Option<Self> {
        let xdg = globals.xdg_shell.as_ref()?;
        let positioner = XdgPositioner::new(xdg)
            .map_err(|e| log::warn!("cannot create popup positioner: {e}"))
            .ok()?;
        positioner.set_size(WIDTH as i32, HEIGHT as i32);
        let (x, y, w, h) = place.anchor;
        positioner.set_anchor_rect(x as i32, y as i32, (w as i32).max(1), (h as i32).max(1));
        // Away from the panel's edge, aligned with the button's start.
        let (anchor, gravity) = match place.edge {
            Edge::Bottom => (Anchor::TopLeft, Gravity::TopRight),
            Edge::Top => (Anchor::BottomLeft, Gravity::BottomRight),
            Edge::Left => (Anchor::TopRight, Gravity::BottomRight),
            Edge::Right => (Anchor::TopLeft, Gravity::BottomLeft),
        };
        positioner.set_anchor(anchor);
        positioner.set_gravity(gravity);
        // On a small screen the compositor makes it smaller (configure gives the size;
        // the list shows fewer rows).
        positioner.set_constraint_adjustment(
            ConstraintAdjustment::SlideX
                | ConstraintAdjustment::SlideY
                | ConstraintAdjustment::FlipY
                | ConstraintAdjustment::ResizeX
                | ConstraintAdjustment::ResizeY,
        );
        let surface = globals.compositor.create_surface(qh);
        let scale = SurfaceScale::new(globals, qh, &surface, place.scale120);
        let popup = Popup::from_surface(None, &positioner, qh, surface, xdg)
            .map_err(|e| log::warn!("cannot create popup: {e}"))
            .ok()?;
        place.parent.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(place.seat, place.serial);
        popup.wl_surface().commit();

        let mut categories = vec![None];
        categories.extend(
            Category::ALL
                .into_iter()
                .filter(|c| apps.iter().any(|a| a.category == *c))
                .map(Some),
        );
        let mut menu = Self {
            popup,
            output: place.output,
            size: (WIDTH, HEIGHT),
            scale,
            pool: None,
            format: render::pick_format(&globals.shm),
            configured: false,
            lang,
            apps,
            windows,
            finder,
            search: 0,
            files: Vec::new(),
            categories,
            category: 0,
            query: String::new(),
            shown: Vec::new(),
            selected: 0,
            scroll: 0,
            hover: Hover::None,
            confirm: None,
            images: HashMap::new(),
        };
        menu.filter();
        Some(menu)
    }

    pub fn is(&self, popup: &Popup) -> bool {
        &self.popup == popup
    }

    pub fn popup(&self) -> &Popup {
        &self.popup
    }

    pub fn surface(&self) -> &WlSurface {
        self.popup.wl_surface()
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.scale.is(obj)
    }

    pub fn set_scale120(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        scale120: u32,
    ) {
        if self.scale.set(scale120) {
            self.images.clear();
            if self.configured {
                self.draw(globals, text, theme, icons);
            }
        }
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        size: (i32, i32),
    ) {
        if size.0 > 0 && size.1 > 0 {
            self.size = (size.0 as u32, size.1 as u32);
            self.reveal();
        }
        self.configured = true;
        self.draw(globals, text, theme, icons);
    }

    /// The applications to show: the search over all of them, else the category's.
    fn filter(&mut self) {
        let index = |a: &App| self.apps.iter().position(|b| std::ptr::eq(a, b));
        self.shown = if self.query.trim().is_empty() {
            let cat = self.categories.get(self.category).copied().flatten();
            (0..self.apps.len())
                .filter(|&i| cat.is_none_or(|c| self.apps[i].category == c))
                .map(Row::App)
                .collect()
        } else {
            let mut rows: Vec<Row> = apps::search(&self.apps, &self.query)
                .into_iter()
                .filter_map(index)
                .map(Row::App)
                .collect();
            let windows = matching(&self.windows, &self.query).map(Row::Window);
            let after = rows.len().min(1);
            rows.splice(after..after, windows);
            if let Some(sum) = crate::calc::result(&self.query, self.lang != Lang::En) {
                rows.insert(0, Row::Sum(sum));
            }
            rows
        };
        self.selected = 0;
        self.scroll = 0;
        self.files.clear();
        self.images.retain(|id, _| !id.starts_with(FILE_ID));
        if let Some(finder) = &self.finder {
            // Numbers to add up are not a file's name.
            let sum = matches!(self.shown.first(), Some(Row::Sum(_)));
            self.search = finder.search(if sum { "" } else { self.query.trim() });
        }
        log::debug!(
            "application menu: {} shown for {:?}",
            self.shown.len(),
            self.query
        );
    }

    /// The files found arrived: they go below what is there, so that nothing moves under
    /// the pointer or the selection.
    pub fn found(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        answer: Answer,
    ) {
        if answer.search != self.search || answer.files.is_empty() {
            return;
        }
        self.files = answer.files;
        self.shown.extend((0..self.files.len()).map(Row::File));
        self.draw(globals, text, theme, icons);
    }

    fn visible_rows(&self) -> usize {
        let list_h = self.size.1.saturating_sub(PAD * 3 + SEARCH_H);
        (list_h / ROW_H).max(1) as usize
    }

    /// Keep the selected row on screen.
    fn reveal(&mut self) {
        let rows = self.visible_rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
    }

    fn list_rect(&self) -> (u32, u32, u32, u32) {
        let x = PAD * 2 + CATS_W;
        let y = PAD * 2 + SEARCH_H;
        (
            x,
            y,
            self.size.0.saturating_sub(x + PAD),
            self.size.1.saturating_sub(y + PAD),
        )
    }

    /// The session buttons' top (logical px), below the categories when they fit.
    fn session_top(&self) -> Option<u32> {
        let y = self.size.1.checked_sub(PAD + CAT_H)?;
        let cats_end = PAD * 2 + SEARCH_H + self.categories.len() as u32 * CAT_H;
        (y >= cats_end + LABEL_H).then_some(y)
    }

    /// Session button `i`: its left edge and width (logical px).
    fn session_button(i: usize) -> (u32, u32) {
        let n = Action::ALL.len() as u32;
        let w = CATS_W / n;
        (PAD + (CATS_W - w * n) / 2 + i as u32 * w, w)
    }

    /// The confirmation's buttons (logical px): confirm, cancel.
    fn ask_buttons(&self) -> [(u32, u32, u32, u32); 2] {
        let (lx, ly, lw, lh) = self.list_rect();
        let gap = 12;
        let x = lx + lw.saturating_sub(ASK_W * 2 + gap) / 2;
        let y = ly + lh / 2 + 12;
        [(x + ASK_W + gap, y, ASK_W, ASK_H), (x, y, ASK_W, ASK_H)]
    }

    fn hit(&self, (px, py): (f64, f64)) -> Hover {
        let (px, py) = (px as u32, py as u32);
        let top = PAD * 2 + SEARCH_H;
        if py < top {
            return Hover::None;
        }
        if let Some(y) = self.session_top()
            && (y..y + CAT_H).contains(&py)
        {
            return (0..Action::ALL.len())
                .find(|&i| {
                    let (x, w) = Self::session_button(i);
                    (x..x + w).contains(&px)
                })
                .map_or(Hover::None, Hover::Session);
        }
        if self.confirm.is_some() {
            let inside =
                |(x, y, w, h): (u32, u32, u32, u32)| (x..x + w).contains(&px) && (y..y + h).contains(&py);
            let [yes, no] = self.ask_buttons();
            if inside(yes) {
                return Hover::Confirm;
            }
            if inside(no) {
                return Hover::Cancel;
            }
        }
        if (PAD..PAD + CATS_W).contains(&px) {
            let i = ((py - top) / CAT_H) as usize;
            return if i < self.categories.len() {
                Hover::Category(i)
            } else {
                Hover::None
            };
        }
        let (lx, ly, lw, lh) = self.list_rect();
        if self.confirm.is_none() && px >= lx && px < lx + lw && py >= ly && py < ly + lh {
            let i = self.scroll + ((py - ly) / ROW_H) as usize;
            if i < self.shown.len() {
                return Hover::Row(i);
            }
        }
        Hover::None
    }

    /// The pointer moved to `pos` (None: it left).
    pub fn motion(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        pos: Option<(f64, f64)>,
    ) {
        let hover = pos.map_or(Hover::None, |p| self.hit(p));
        if hover != self.hover {
            self.hover = hover;
            self.draw(globals, text, theme, icons);
        }
    }

    /// A button press at `pos`: left starts an application or picks a category, right
    /// asks for the item's menu.
    pub fn press(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        pos: (f64, f64),
        right: bool,
    ) -> Option<Event> {
        match self.hit(pos) {
            Hover::Category(i) if !right => {
                self.confirm = None;
                self.query.clear();
                self.category = i;
                self.filter();
                self.draw(globals, text, theme, icons);
                None
            }
            Hover::Session(i) if !right => {
                let action = Action::ALL[i];
                if !action.needs_confirm() {
                    return Some(Event::Session(action));
                }
                self.confirm = Some(action);
                self.draw(globals, text, theme, icons);
                None
            }
            Hover::Confirm if !right => self.confirm.map(Event::Session),
            Hover::Cancel if !right => {
                self.confirm = None;
                self.draw(globals, text, theme, icons);
                None
            }
            Hover::Row(i) => match self.shown.get(i) {
                Some(&Row::App(a)) if right => Some(Event::ItemMenu(self.apps[a].clone(), pos)),
                // The folder a file is in.
                Some(&Row::File(f)) if right => {
                    self.files[f].path.parent().map(|p| Event::File(p.to_owned()))
                }
                _ if right => None,
                _ => self.chosen(i),
            },
            _ => None,
        }
    }

    /// What picking line `i` does.
    fn chosen(&self, i: usize) -> Option<Event> {
        Some(match self.shown.get(i)? {
            Row::App(a) => Event::Launch(self.apps[*a].clone()),
            Row::Window(w) => Event::Window(self.windows[*w].key),
            Row::Sum(text) => Event::Copy(text.clone()),
            Row::File(f) => Event::File(self.files[*f].path.clone()),
        })
    }

    /// Wheel: `steps` > 0 scrolls down.
    pub fn scroll(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        steps: i32,
    ) {
        let rows = self.visible_rows();
        let max = self.shown.len().saturating_sub(rows);
        let next = if steps > 0 {
            (self.scroll + WHEEL_ROWS * steps as usize).min(max)
        } else {
            self.scroll
                .saturating_sub(WHEEL_ROWS * steps.unsigned_abs() as usize)
        };
        if next != self.scroll {
            self.scroll = next;
            // Keep the selection visible, as the keyboard would leave it.
            self.selected = self.selected.clamp(self.scroll, self.scroll + rows - 1);
            self.draw(globals, text, theme, icons);
        }
    }

    pub fn key(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        ev: &KeyEvent,
    ) -> Option<Event> {
        if let Some(action) = self.confirm {
            match ev.keysym {
                Keysym::Return | Keysym::KP_Enter => return Some(Event::Session(action)),
                Keysym::Escape => {
                    self.confirm = None;
                    self.draw(globals, text, theme, icons);
                    return None;
                }
                // Shift, Ctrl and the like alone keep the question.
                k if k.is_modifier_key() => return None,
                // Anything else goes back to the applications, shown at once: the key
                // itself may change nothing else and return early.
                _ => {
                    self.confirm = None;
                    self.draw(globals, text, theme, icons);
                }
            }
        }
        let rows = self.visible_rows();
        let last = self.shown.len().saturating_sub(1);
        match ev.keysym {
            Keysym::Escape => {
                if self.query.is_empty() {
                    return Some(Event::Close);
                }
                self.query.clear();
                self.filter();
            }
            Keysym::Return | Keysym::KP_Enter => {
                return self.chosen(self.selected);
            }
            Keysym::Down | Keysym::KP_Down => self.selected = (self.selected + 1).min(last),
            Keysym::Up | Keysym::KP_Up => self.selected = self.selected.saturating_sub(1),
            Keysym::Page_Down | Keysym::KP_Page_Down => self.selected = (self.selected + rows).min(last),
            Keysym::Page_Up | Keysym::KP_Page_Up => self.selected = self.selected.saturating_sub(rows),
            Keysym::Home | Keysym::KP_Home => self.selected = 0,
            Keysym::End | Keysym::KP_End => self.selected = last,
            Keysym::BackSpace => {
                self.query.pop()?;
                self.filter();
            }
            _ => {
                let typed: String = ev
                    .utf8
                    .as_deref()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect();
                if typed.is_empty() {
                    return None;
                }
                self.query.push_str(&typed);
                self.filter();
            }
        }
        self.reveal();
        self.draw(globals, text, theme, icons);
        None
    }

    /// What is chosen now, in words: the question asked, or the program and its place.
    pub fn spoken(&self) -> String {
        if let Some(action) = self.confirm {
            return tr::tr(self.lang, action.question().0).to_owned();
        }
        match self.shown.get(self.selected) {
            Some(row) => {
                let name = match row {
                    Row::App(i) => self.apps[*i].entry.name.clone(),
                    Row::Window(i) => format!(
                        "{}, {}",
                        tr::tr(self.lang, Msg::OpenWindow),
                        self.windows[*i].title
                    ),
                    Row::Sum(text) => format!("= {text}"),
                    Row::File(i) => format!("{}, {}", self.files[*i].name, self.files[*i].place),
                };
                format!("{name}, {}/{}", self.selected + 1, self.shown.len())
            }
            None => tr::tr(self.lang, Msg::SpeakNothing).to_owned(),
        }
    }

    fn draw(&mut self, globals: &Globals, text: &mut Text, theme: &Theme, icons: &mut Icons) {
        if !self.configured {
            return;
        }
        let (lw, lh) = self.size;
        let Some(mut pm) = Pixmap::new(self.scale.device(lw), self.scale.device(lh)) else {
            return;
        };
        let f = pm.width() as f32 / lw.max(1) as f32;
        let d = |v: u32| (v as f32 * f).round();
        let fg = theme.foreground;
        let dim = Color { a: 0xa0, ..fg };
        let accent = theme.accent;

        // Background with the accent as a thin border.
        render::fill_rounded(
            &mut pm,
            0.0,
            0.0,
            d(lw),
            d(lh),
            d(10),
            Color {
                a: 0xf4,
                ..theme.background
            },
        );
        stroke(&mut pm, d(lw), d(lh), d(10), f, Color { a: 0x90, ..accent });

        // Search field.
        let (sx, sy, sw, sh) = (d(PAD), d(PAD), d(lw - 2 * PAD), d(SEARCH_H));
        render::fill_rounded(
            &mut pm,
            sx,
            sy,
            sw,
            sh,
            d(8),
            // A shade of the text color: visible on dark and light schemes.
            Color {
                a: 0x1c,
                ..theme.foreground
            },
        );
        let body = theme.font_size.get() as f32 * f;
        let style = |color: Color, px: f32| Style {
            font: &theme.font,
            px,
            color,
        };
        let field = Rect {
            x: sx as u32,
            y: sy as u32,
            w: sw as u32,
            h: sh as u32,
        };
        let (shown_text, color) = if self.query.is_empty() {
            (tr::tr(self.lang, Msg::SearchApps).to_string(), dim)
        } else {
            (self.query.clone(), fg)
        };
        let st = style(color, body * 1.05);
        let (tw, th) = text.measure(&shown_text, &st);
        let tx = (sx + d(12)) as i32;
        let ty = (sy + (sh - th as f32) / 2.0) as i32;
        text.draw(&mut pm, &shown_text, &st, tx, ty, field);
        // Caret after the typed text.
        let caret_x = if self.query.is_empty() {
            tx as f32
        } else {
            tx as f32 + tw as f32 + f
        };
        render::fill_rounded(
            &mut pm,
            caret_x,
            sy + d(9),
            f.max(1.0) * 1.5,
            sh - d(18),
            0.0,
            accent,
        );

        // Categories.
        let top = PAD * 2 + SEARCH_H;
        for (i, cat) in self.categories.iter().enumerate() {
            let y = d(top + i as u32 * CAT_H);
            let active = i == self.category && self.query.is_empty();
            if active || self.hover == Hover::Category(i) {
                let a = if active { 0x70 } else { 0x30 };
                render::fill_rounded(
                    &mut pm,
                    d(PAD),
                    y,
                    d(CATS_W),
                    d(CAT_H - 2),
                    d(6),
                    Color { a, ..accent },
                );
            }
            let label = category_label(self.lang, *cat);
            let st = style(fg, body);
            let (_, h) = text.measure(label, &st);
            let clip = Rect {
                x: d(PAD) as u32,
                y: y as u32,
                w: d(CATS_W) as u32,
                h: d(CAT_H) as u32,
            };
            text.draw(
                &mut pm,
                label,
                &st,
                (d(PAD) + d(10)) as i32,
                (y + (d(CAT_H - 2) - h as f32) / 2.0) as i32,
                clip,
            );
        }

        // Session buttons, with the name of the one under the pointer above them.
        if let Some(top) = self.session_top() {
            let y = d(top);
            for (i, action) in Action::ALL.into_iter().enumerate() {
                let (x, w) = Self::session_button(i);
                let alpha = if self.confirm == Some(action) {
                    0x70
                } else if self.hover == Hover::Session(i) {
                    0x30
                } else {
                    0
                };
                if alpha > 0 {
                    render::fill_rounded(
                        &mut pm,
                        d(x + 1),
                        y,
                        d(w - 2),
                        d(CAT_H - 2),
                        d(6),
                        Color { a: alpha, ..accent },
                    );
                }
                let size = d(16);
                let ix = d(x) + (d(w) - size) / 2.0;
                let iy = y + (d(CAT_H - 2) - size) / 2.0;
                session_icon(&mut pm, action, ix, iy, size, fg);
            }
            if let Hover::Session(i) = self.hover {
                let label = tr::tr(self.lang, Action::ALL[i].label());
                let st = style(dim, body * 0.9);
                let (w, h) = text.measure(label, &st);
                let ly = d(top - LABEL_H);
                let clip = Rect {
                    x: d(PAD) as u32,
                    y: ly as u32,
                    w: d(CATS_W) as u32,
                    h: d(LABEL_H) as u32,
                };
                let tx = d(PAD) + ((d(CATS_W) - w as f32) / 2.0).max(0.0);
                text.draw(
                    &mut pm,
                    label,
                    &st,
                    tx as i32,
                    (ly + (d(LABEL_H) - h as f32) / 2.0) as i32,
                    clip,
                );
            }
        }

        // Applications.
        let (lx, ly, lw2, lh2) = self.list_rect();
        let icon_px = d(ICON) as u32;
        let rows = if self.confirm.is_some() {
            0
        } else {
            self.visible_rows()
        };
        if let Some(action) = self.confirm {
            let (question, yes) = action.question();
            let clip = Rect {
                x: d(lx) as u32,
                y: d(ly) as u32,
                w: d(lw2) as u32,
                h: d(lh2) as u32,
            };
            let mid = d(ly + lh2 / 2);
            let centered = |w: u32| (d(lx) + ((d(lw2) - w as f32) / 2.0).max(0.0)) as i32;
            let size = d(40);
            session_icon(
                &mut pm,
                action,
                d(lx) + (d(lw2) - size) / 2.0,
                mid - d(118),
                size,
                accent,
            );
            let st = style(fg, body * 1.4);
            let q = tr::tr(self.lang, question);
            let (w, h) = text.measure(q, &st);
            text.draw(&mut pm, q, &st, centered(w), (mid - d(58)) as i32, clip);
            let st = style(dim, body);
            let note = tr::tr(self.lang, Msg::AskNote);
            let (w, _) = text.measure(note, &st);
            text.draw(
                &mut pm,
                note,
                &st,
                centered(w),
                (mid - d(58)) as i32 + h as i32 + d(6) as i32,
                clip,
            );
            for (i, (bx, by, bw, bh)) in self.ask_buttons().into_iter().enumerate() {
                let (label, hovered) = if i == 0 {
                    (tr::tr(self.lang, yes), self.hover == Hover::Confirm)
                } else {
                    (tr::tr(self.lang, Msg::Cancel), self.hover == Hover::Cancel)
                };
                let (fill, color) = match (i, hovered) {
                    (0, false) => (Color { a: 0xd8, ..accent }, theme.background),
                    (0, true) => (Color { a: 0xff, ..accent }, theme.background),
                    (_, false) => (Color { a: 0x1c, ..fg }, fg),
                    (_, true) => (Color { a: 0x34, ..fg }, fg),
                };
                let color = Color { a: 0xff, ..color };
                render::fill_rounded(&mut pm, d(bx), d(by), d(bw), d(bh), d(8), fill);
                let st = style(color, body);
                let (w, h) = text.measure(label, &st);
                let bclip = Rect {
                    x: d(bx) as u32,
                    y: d(by) as u32,
                    w: d(bw) as u32,
                    h: d(bh) as u32,
                };
                text.draw(
                    &mut pm,
                    label,
                    &st,
                    (d(bx) + ((d(bw) - w as f32) / 2.0).max(0.0)) as i32,
                    (d(by) + (d(bh) - h as f32) / 2.0) as i32,
                    bclip,
                );
            }
        } else if self.shown.is_empty() {
            let msg = tr::tr(self.lang, Msg::NoApps);
            let st = style(dim, body);
            let clip = Rect {
                x: d(lx) as u32,
                y: d(ly) as u32,
                w: d(lw2) as u32,
                h: d(lh2) as u32,
            };
            text.draw(
                &mut pm,
                msg,
                &st,
                (d(lx) + d(12)) as i32,
                (d(ly) + d(12)) as i32,
                clip,
            );
        }
        for (row, shown) in self.shown.iter().enumerate().skip(self.scroll).take(rows) {
            let y = d(ly + (row - self.scroll) as u32 * ROW_H);
            if row == self.selected {
                render::fill_rounded(
                    &mut pm,
                    d(lx),
                    y,
                    d(lw2),
                    d(ROW_H - 2),
                    d(6),
                    Color { a: 0x70, ..accent },
                );
            } else if self.hover == Hover::Row(row) {
                render::fill_rounded(
                    &mut pm,
                    d(lx),
                    y,
                    d(lw2),
                    d(ROW_H - 2),
                    d(6),
                    Color { a: 0x30, ..accent },
                );
            }
            let (id, name, detail, icon) = match shown {
                Row::App(i) => {
                    let app = &self.apps[*i];
                    let detail = if app.entry.generic_name.is_empty() {
                        &app.entry.comment
                    } else {
                        &app.entry.generic_name
                    };
                    (
                        app.id.clone(),
                        app.entry.name.clone(),
                        detail.clone(),
                        app.entry.icon.as_str(),
                    )
                }
                Row::Window(i) => {
                    let w = &self.windows[*i];
                    let detail = format!("{} · {}", tr::tr(self.lang, Msg::OpenWindow), w.app);
                    // Not a desktop file's ID: those have no "/".
                    (format!("window/{}", w.key), w.title.clone(), detail, "")
                }
                Row::Sum(text) => (
                    "calculator/".into(),
                    format!("= {text}"),
                    tr::tr(self.lang, Msg::EnterCopies).into(),
                    "accessories-calculator",
                ),
                Row::File(i) => {
                    let f = &self.files[*i];
                    (format!("{FILE_ID}{i}"), f.name.clone(), f.place.clone(), "")
                }
            };
            let image = self.images.entry(id).or_insert_with(|| {
                let own = match shown {
                    Row::Window(i) => self.windows[*i].icon.clone(),
                    _ => None,
                };
                let names: Vec<&str> = match shown {
                    Row::File(i) => self.files[*i].icons.iter().map(String::as_str).collect(),
                    _ => vec![icon, "application-x-executable"],
                };
                own.or_else(|| icons.lookup_any(&names, ICON, self.scale.get().div_ceil(120)))
                    .and_then(|p| jantar_xdg::icons::render(&p, icon_px))
            });
            if let Some(img) = image {
                let iy = y + (d(ROW_H - 2) - img.height() as f32) / 2.0;
                pm.draw_pixmap(
                    (d(lx) + d(8)) as i32,
                    iy as i32,
                    img.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            let tx = d(lx) + d(8 + ICON + 10);
            let clip = Rect {
                x: tx as u32,
                y: y as u32,
                w: (d(lx + lw2) - tx - d(8)).max(0.0) as u32,
                h: d(ROW_H) as u32,
            };
            let name_st = style(fg, body);
            let (_, nh) = text.measure(&name, &name_st);
            if detail.is_empty() {
                text.draw(
                    &mut pm,
                    &name,
                    &name_st,
                    tx as i32,
                    (y + (d(ROW_H - 2) - nh as f32) / 2.0) as i32,
                    clip,
                );
            } else {
                let det_st = style(dim, body * 0.85);
                let (_, dh) = text.measure(&detail, &det_st);
                let y0 = y + (d(ROW_H - 2) - (nh + dh) as f32) / 2.0;
                text.draw(&mut pm, &name, &name_st, tx as i32, y0 as i32, clip);
                text.draw(
                    &mut pm,
                    &detail,
                    &det_st,
                    tx as i32,
                    (y0 + nh as f32) as i32,
                    clip,
                );
            }
        }

        let len = pm.data().len();
        if self.pool.as_ref().is_none_or(|p| p.len() < len) {
            match SlotPool::new(len * 2, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("cannot create the menu buffer pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else { return };
        let target = self.scale.target((lw, lh));
        render::present(pool, self.format, self.popup.wl_surface(), &pm, target, &[]);
    }
}

/// The windows with every word of `query` in their title or application's name, at most
/// [`MAX_WINDOWS`]. One letter is in every other title: it finds none.
fn matching<'a>(windows: &'a [OpenWindow], query: &str) -> impl Iterator<Item = usize> + 'a {
    let query = apps::fold(query.trim());
    let words: Vec<String> = query.split_whitespace().map(str::to_string).collect();
    let long = query.chars().count() > 1;
    windows
        .iter()
        .enumerate()
        .filter(move |(_, w)| {
            let of = apps::fold(&format!("{} {}", w.title, w.app));
            long && words.iter().all(|t| of.contains(t.as_str()))
        })
        .map(|(i, _)| i)
        .take(MAX_WINDOWS)
}

fn category_label(lang: Lang, cat: Option<Category>) -> &'static str {
    let msg = match cat {
        None => Msg::AllApps,
        Some(Category::Office) => Msg::CatOffice,
        Some(Category::Graphics) => Msg::CatGraphics,
        Some(Category::Internet) => Msg::CatInternet,
        Some(Category::Multimedia) => Msg::CatMultimedia,
        Some(Category::Development) => Msg::CatDevelopment,
        Some(Category::Games) => Msg::CatGames,
        Some(Category::Education) => Msg::CatEducation,
        Some(Category::Science) => Msg::CatScience,
        Some(Category::Utilities) => Msg::CatUtilities,
        Some(Category::System) => Msg::CatSystem,
        Some(Category::Settings) => Msg::CatSettings,
        Some(Category::Other) => Msg::CatOther,
    };
    tr::tr(lang, msg)
}

/// The icon of a session button, `size` px square with its top left corner at (`x`, `y`).
fn session_icon(pm: &mut Pixmap, action: Action, x: f32, y: f32, size: f32, c: Color) {
    let u = size / 16.0;
    let mut pb = tiny_skia::PathBuilder::new();
    match action {
        Action::Lock => return padlock(pm, x, y, size, c),
        Action::Sleep => return moon(pm, x, y, size, c),
        Action::LogOut => {
            // A door frame open to the right, an arrow leaving through it.
            pb.move_to(x + 9.0 * u, y + 2.0 * u);
            pb.line_to(x + 2.5 * u, y + 2.0 * u);
            pb.line_to(x + 2.5 * u, y + 14.0 * u);
            pb.line_to(x + 9.0 * u, y + 14.0 * u);
            pb.move_to(x + 6.5 * u, y + 8.0 * u);
            pb.line_to(x + 14.5 * u, y + 8.0 * u);
            pb.move_to(x + 11.5 * u, y + 5.0 * u);
            pb.line_to(x + 14.5 * u, y + 8.0 * u);
            pb.line_to(x + 11.5 * u, y + 11.0 * u);
        }
        Action::Restart => {
            // A circle open at the top, clockwise, a filled arrowhead at its end.
            let (cx, cy, r, end) = (x + 8.0 * u, y + 8.5 * u, 5.5 * u, 235.0_f32);
            arc(&mut pb, cx, cy, r, -40.0, end);
            let (px, py) = polar(cx, cy, r, end);
            let (n, t) = {
                let a = end.to_radians();
                ((a.cos(), a.sin()), (-a.sin(), a.cos()))
            };
            let mut head = tiny_skia::PathBuilder::new();
            head.move_to(px + t.0 * 3.2 * u, py + t.1 * 3.2 * u);
            head.line_to(
                px + n.0 * 2.8 * u - t.0 * 0.6 * u,
                py + n.1 * 2.8 * u - t.1 * 0.6 * u,
            );
            head.line_to(
                px - n.0 * 2.8 * u - t.0 * 0.6 * u,
                py - n.1 * 2.8 * u - t.1 * 0.6 * u,
            );
            head.close();
            if let Some(path) = head.finish() {
                let mut paint = Paint::default();
                paint.set_color_rgba8(c.r, c.g, c.b, c.a);
                paint.anti_alias = true;
                pm.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
        Action::PowerOff => {
            // The power symbol: a circle open at the top, a bar through the gap.
            arc(&mut pb, x + 8.0 * u, y + 8.5 * u, 6.0 * u, -55.0, 235.0);
            pb.move_to(x + 8.0 * u, y + 1.0 * u);
            pb.line_to(x + 8.0 * u, y + 8.0 * u);
        }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, c.a);
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke {
            width: 1.8 * u,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..tiny_skia::Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// The point at `deg` degrees (clockwise from 3 o'clock) on a circle.
fn polar(cx: f32, cy: f32, r: f32, deg: f32) -> (f32, f32) {
    let a = deg.to_radians();
    (cx + r * a.cos(), cy + r * a.sin())
}

/// An arc from `from` to `to` degrees (clockwise from 3 o'clock) as short lines.
fn arc(pb: &mut tiny_skia::PathBuilder, cx: f32, cy: f32, r: f32, from: f32, to: f32) {
    const STEPS: u32 = 32;
    let (sx, sy) = polar(cx, cy, r, from);
    pb.move_to(sx, sy);
    for i in 1..=STEPS {
        let (px, py) = polar(cx, cy, r, from + (to - from) * i as f32 / STEPS as f32);
        pb.line_to(px, py);
    }
}

/// A crescent moon `size` px square: a disc with an offset disc cut out of it.
fn moon(pm: &mut Pixmap, x: f32, y: f32, size: f32, c: Color) {
    let px = size.ceil().max(1.0) as u32 + 2;
    let Some(mut m) = Pixmap::new(px, px) else { return };
    let u = size / 16.0;
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = true;
    let disc = |cx: f32, cy: f32, r: f32| tiny_skia::PathBuilder::from_circle(cx, cy, r);
    if let Some(p) = disc(8.0 * u, 8.5 * u, 6.5 * u) {
        m.fill_path(
            &p,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    paint.blend_mode = tiny_skia::BlendMode::Clear;
    if let Some(p) = disc(11.5 * u, 5.0 * u, 5.5 * u) {
        m.fill_path(
            &p,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    pm.draw_pixmap(
        x.round() as i32,
        y.round() as i32,
        m.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

/// A padlock `size` px high with its top left corner at (`x`, `y`).
fn padlock(pm: &mut Pixmap, x: f32, y: f32, size: f32, c: Color) {
    let u = size / 16.0;
    // The body.
    render::fill_rounded(pm, x + u, y + 7.0 * u, 14.0 * u, 9.0 * u, 2.0 * u, c);
    // The shackle: an arch over the body.
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x + 4.0 * u, y + 7.5 * u);
    pb.line_to(x + 4.0 * u, y + 5.0 * u);
    pb.cubic_to(
        x + 4.0 * u,
        y + 0.5 * u,
        x + 12.0 * u,
        y + 0.5 * u,
        x + 12.0 * u,
        y + 5.0 * u,
    );
    pb.line_to(x + 12.0 * u, y + 7.5 * u);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.r, c.g, c.b, c.a);
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke {
            width: 2.0 * u,
            ..tiny_skia::Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn stroke(pm: &mut Pixmap, w: f32, h: f32, r: f32, width: f32, c: Color) {
    let half = width / 2.0;
    let Some(path) = render::rounded_path(half, half, w - width, h - width, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = true;
    let stroke = tiny_skia::Stroke {
        width,
        ..Default::default()
    };
    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_found_by_title_and_program() {
        let w = |key, title: &str, app: &str| OpenWindow {
            key,
            title: title.into(),
            app: app.into(),
            icon: None,
        };
        let windows = [
            w(1, "Zażółć gęślą — Firefox", "Firefox"),
            w(2, "notatki.txt", "Edytor tekstu"),
            w(3, "Poczta", "Firefox"),
        ];
        let found = |q: &str| matching(&windows, q).collect::<Vec<_>>();
        assert_eq!(found("firefox"), [0, 2]);
        assert_eq!(found("ZAZOLC fire"), [0]);
        assert_eq!(found("edytor notatki"), [1]);
        assert!(found("f").is_empty() && found("  ").is_empty() && found("gimp").is_empty());
    }
}
