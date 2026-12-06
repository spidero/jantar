//! The application menu (stage 4): an xdg_popup with a grab on the panel, next to the
//! launcher button. The compositor closes it on a click elsewhere and gives it the
//! keyboard while it is open.
//!
//! Layout (logical px): a search field on top, categories on the left, applications
//! on the right. Typing searches all applications; arrows, Page Up/Down, Enter and Esc
//! work as in other menus.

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

use crate::render;
use crate::scale::SurfaceScale;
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
/// Rows moved by one wheel step.
const WHEEL_ROWS: usize = 3;

/// What the shell should do after an event on the menu.
pub enum Event {
    Launch(App),
    /// The menu of application `App` at this place of the popup (pin, unpin).
    ItemMenu(App, (f64, f64)),
    /// Lock the screen.
    Lock,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hover {
    None,
    Category(usize),
    Row(usize),
    /// The lock button at the bottom of the category column.
    Lock,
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
    /// Categories that have applications (None: all).
    categories: Vec<Option<Category>>,
    category: usize,
    query: String,
    /// Indices into `apps` shown now.
    shown: Vec<usize>,
    selected: usize,
    /// First visible row.
    scroll: usize,
    hover: Hover,
    /// Icon images by desktop file ID at the current device size.
    images: HashMap<String, Option<Pixmap>>,
}

impl AppMenu {
    pub fn open(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        place: Placement,
        apps: Vec<App>,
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
            categories,
            category: 0,
            query: String::new(),
            shown: Vec::new(),
            selected: 0,
            scroll: 0,
            hover: Hover::None,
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
                .collect()
        } else {
            apps::search(&self.apps, &self.query)
                .into_iter()
                .filter_map(index)
                .collect()
        };
        self.selected = 0;
        self.scroll = 0;
        log::debug!(
            "application menu: {} shown for {:?}",
            self.shown.len(),
            self.query
        );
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

    /// The lock button's top (logical px), below the categories when they fit.
    fn lock_top(&self) -> Option<u32> {
        let y = self.size.1.checked_sub(PAD + CAT_H)?;
        let cats_end = PAD * 2 + SEARCH_H + self.categories.len() as u32 * CAT_H;
        (y >= cats_end + PAD).then_some(y)
    }

    fn hit(&self, (px, py): (f64, f64)) -> Hover {
        let (px, py) = (px as u32, py as u32);
        let top = PAD * 2 + SEARCH_H;
        if py < top {
            return Hover::None;
        }
        if (PAD..PAD + CATS_W).contains(&px) && self.lock_top().is_some_and(|y| (y..y + CAT_H).contains(&py))
        {
            return Hover::Lock;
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
        if px >= lx && px < lx + lw && py >= ly && py < ly + lh {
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
                self.query.clear();
                self.category = i;
                self.filter();
                self.draw(globals, text, theme, icons);
                None
            }
            Hover::Lock if !right => Some(Event::Lock),
            Hover::Row(i) => {
                let app = self.apps[self.shown[i]].clone();
                Some(if right {
                    Event::ItemMenu(app, pos)
                } else {
                    Event::Launch(app)
                })
            }
            _ => None,
        }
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
                return self
                    .shown
                    .get(self.selected)
                    .map(|&i| Event::Launch(self.apps[i].clone()));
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

        // The lock button.
        if let Some(top) = self.lock_top() {
            let y = d(top);
            if self.hover == Hover::Lock {
                render::fill_rounded(
                    &mut pm,
                    d(PAD),
                    y,
                    d(CATS_W),
                    d(CAT_H - 2),
                    d(6),
                    Color { a: 0x30, ..accent },
                );
            }
            let size = d(16);
            let iy = y + (d(CAT_H - 2) - size) / 2.0;
            padlock(&mut pm, d(PAD) + d(10), iy, size, fg);
            let label = tr::tr(self.lang, Msg::LockScreen);
            let st = style(fg, body);
            let (_, h) = text.measure(label, &st);
            let clip = Rect {
                x: d(PAD) as u32,
                y: y as u32,
                w: d(CATS_W) as u32,
                h: d(CAT_H) as u32,
            };
            let tx = d(PAD) + d(10) + size + d(8);
            text.draw(
                &mut pm,
                label,
                &st,
                tx as i32,
                (y + (d(CAT_H - 2) - h as f32) / 2.0) as i32,
                clip,
            );
        }

        // Applications.
        let (lx, ly, lw2, lh2) = self.list_rect();
        let icon_px = d(ICON) as u32;
        let rows = self.visible_rows();
        if self.shown.is_empty() {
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
        for (row, &ai) in self.shown.iter().enumerate().skip(self.scroll).take(rows) {
            let app = &self.apps[ai];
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
            let image = self.images.entry(app.id.clone()).or_insert_with(|| {
                let names = [app.entry.icon.as_str(), "application-x-executable"];
                icons
                    .lookup_any(&names, ICON, self.scale.get().div_ceil(120))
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
            let detail = if app.entry.generic_name.is_empty() {
                &app.entry.comment
            } else {
                &app.entry.generic_name
            };
            let (_, nh) = text.measure(&app.entry.name, &name_st);
            if detail.is_empty() {
                text.draw(
                    &mut pm,
                    &app.entry.name,
                    &name_st,
                    tx as i32,
                    (y + (d(ROW_H - 2) - nh as f32) / 2.0) as i32,
                    clip,
                );
            } else {
                let det_st = style(dim, body * 0.85);
                let (_, dh) = text.measure(detail, &det_st);
                let y0 = y + (d(ROW_H - 2) - (nh + dh) as f32) / 2.0;
                text.draw(&mut pm, &app.entry.name, &name_st, tx as i32, y0 as i32, clip);
                text.draw(&mut pm, detail, &det_st, tx as i32, (y0 + nh as f32) as i32, clip);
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
