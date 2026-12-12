//! The run dialog (Alt+F2, `jantar-shell msg run`): a field on top of everything where
//! a program's name or a command is typed. Installed applications that match are listed
//! under it; Enter starts the chosen row, Esc closes.
//!
//! An overlay layer surface with the keyboard to itself, on the monitor the compositor
//! picks (the one with the focus), a little below the top edge. A command that names a
//! program on `PATH` comes first; otherwise the applications do.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text};
use jantar_xdg::apps::{self, App};
use jantar_xdg::icons::Icons;
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_shm::Format, wl_surface::WlSurface},
        },
        protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
    },
    seat::keyboard::{KeyEvent, Keysym, Modifiers},
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{Paint, Pixmap, PixmapPaint, Transform};

use crate::render;
use crate::scale::SurfaceScale;
use crate::shell::{Globals, Shell};
use crate::tr::{self, Lang, Msg};

/// Sizes (logical px).
const WIDTH: u32 = 600;
const PAD: u32 = 12;
const FIELD_H: u32 = 44;
const ROW_H: u32 = 44;
const ICON: u32 = 28;
/// Distance from the top of the screen.
const TOP: i32 = 140;
/// Rows under the field at most.
const MAX_ROWS: usize = 6;
/// Longest command typed.
const MAX_LEN: usize = 1024;

/// What the shell should do after an event in the dialog.
pub enum Event {
    Launch(Box<App>),
    /// A typed command: the program and its arguments.
    Run(Vec<String>),
    Close,
}

#[derive(Clone, PartialEq)]
enum Row {
    /// The typed text as a command (its program was found).
    Command,
    /// `apps[i]`.
    App(usize),
}

pub struct Runner {
    layer: LayerSurface,
    size: (u32, u32),
    scale: SurfaceScale,
    pool: Option<SlotPool>,
    format: Format,
    configured: bool,
    lang: Lang,
    apps: Vec<App>,
    query: String,
    rows: Vec<Row>,
    selected: usize,
    /// Icon images by desktop file ID at the current device size.
    images: HashMap<String, Option<Pixmap>>,
}

impl Runner {
    pub fn open(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        apps: Vec<App>,
        lang: Lang,
        scale120: u32,
    ) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let scale = SurfaceScale::new(globals, qh, &surface, scale120);
        // No output: the compositor puts it where the focus is.
        let layer =
            globals
                .layer_shell
                .create_layer_surface(qh, surface, Layer::Overlay, Some("jantar-run"), None);
        layer.set_anchor(Anchor::TOP);
        layer.set_margin(TOP, 0, 0, 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        let size = (WIDTH, height(0));
        layer.set_size(size.0, size.1);
        layer.commit();
        log::debug!("run dialog opened ({} applications)", apps.len());
        Self {
            layer,
            size,
            scale,
            pool: None,
            format: render::pick_format(&globals.shm),
            configured: false,
            lang,
            apps,
            query: String::new(),
            rows: Vec::new(),
            selected: 0,
            images: HashMap::new(),
        }
    }

    pub fn surface(&self) -> &WlSurface {
        self.layer.wl_surface()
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
            self.draw(globals, text, theme, icons);
        }
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        size: (u32, u32),
    ) {
        if size.0 > 0 && size.1 > 0 {
            self.size = size;
        }
        self.configured = true;
        self.draw(globals, text, theme, icons);
    }

    pub fn key(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        icons: &mut Icons,
        ev: &KeyEvent,
        mods: Modifiers,
    ) -> Option<Event> {
        let last = self.rows.len().saturating_sub(1);
        match ev.keysym {
            Keysym::Escape => return Some(Event::Close),
            Keysym::Return | Keysym::KP_Enter => return self.chosen(self.selected),
            Keysym::Down | Keysym::KP_Down | Keysym::Tab => self.selected = (self.selected + 1).min(last),
            Keysym::Up | Keysym::KP_Up | Keysym::ISO_Left_Tab => {
                self.selected = self.selected.saturating_sub(1)
            }
            Keysym::BackSpace if mods.ctrl => {
                self.query.clear();
                self.filter();
            }
            Keysym::BackSpace => {
                self.query.pop()?;
                self.filter();
            }
            _ if mods.ctrl || mods.alt || mods.logo => return None,
            _ => {
                let typed: String = (ev.utf8.as_deref().unwrap_or_default().chars())
                    .filter(|c| !c.is_control())
                    .collect();
                if typed.is_empty() || self.query.len() + typed.len() > MAX_LEN {
                    return None;
                }
                self.query.push_str(&typed);
                self.filter();
            }
        }
        self.resize();
        self.draw(globals, text, theme, icons);
        None
    }

    /// A press at `pos` (logical, on the dialog): the row there starts.
    pub fn press(&mut self, pos: (f64, f64)) -> Option<Event> {
        let top = f64::from(PAD + FIELD_H + PAD);
        if pos.1 < top || pos.0 < f64::from(PAD) || pos.0 > f64::from(WIDTH - PAD) {
            return None;
        }
        self.chosen(((pos.1 - top) / f64::from(ROW_H)) as usize)
    }

    fn chosen(&self, index: usize) -> Option<Event> {
        match self.rows.get(index)? {
            Row::Command => Some(Event::Run(command(&self.query)?)),
            Row::App(i) => Some(Event::Launch(Box::new(self.apps[*i].clone()))),
        }
    }

    /// The rows for the typed text.
    fn filter(&mut self) {
        self.rows.clear();
        self.selected = 0;
        if self.query.trim().is_empty() {
            return;
        }
        let runnable = command(&self.query).is_some_and(|c| program_exists(&c[0]));
        let found = apps::search(&self.apps, &self.query);
        let apps = found
            .into_iter()
            .filter_map(|a| self.apps.iter().position(|b| std::ptr::eq(a, b)))
            .map(Row::App);
        // A typed program (with its arguments) wins over a name that only resembles it.
        if runnable {
            self.rows.push(Row::Command);
        }
        self.rows.extend(apps.take(MAX_ROWS - usize::from(runnable)));
    }

    /// The height for the rows now shown.
    fn resize(&mut self) {
        let shown = if self.query.trim().is_empty() {
            0
        } else {
            self.rows.len().max(1)
        };
        let size = (WIDTH, height(shown));
        if size != self.size {
            self.size = size;
            self.layer.set_size(size.0, size.1);
            self.layer.commit();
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
        let body = theme.font_size.get() as f32 * f;
        let style = |color: Color, px: f32| Style {
            font: &theme.font,
            px,
            color,
        };

        render::fill_rounded(
            &mut pm,
            0.0,
            0.0,
            d(lw),
            d(lh),
            d(12),
            Color {
                a: 0xf4,
                ..theme.background
            },
        );
        stroke(&mut pm, d(lw), d(lh), d(12), f, Color { a: 0x90, ..accent });

        // The field: a "run" mark, then the text or the hint, and the caret.
        let (sx, sy, sw, sh) = (d(PAD), d(PAD), d(lw - 2 * PAD), d(FIELD_H));
        render::fill_rounded(&mut pm, sx, sy, sw, sh, d(8), Color { a: 0x1c, ..fg });
        let mark_st = style(accent, body * 1.25);
        let (mw, mh) = text.measure("›", &mark_st);
        let field = Rect {
            x: sx as u32,
            y: sy as u32,
            w: sw as u32,
            h: sh as u32,
        };
        text.draw(
            &mut pm,
            "›",
            &mark_st,
            (sx + d(12)) as i32,
            (sy + (sh - mh as f32) / 2.0) as i32,
            field,
        );
        let tx = sx + d(12) + mw as f32 + d(10);
        let (shown, color) = if self.query.is_empty() {
            (tr::tr(self.lang, Msg::RunHint).to_owned(), dim)
        } else {
            (self.query.clone(), fg)
        };
        let st = style(color, body * 1.1);
        let (tw, th) = text.measure(&shown, &st);
        // A long command shows its end.
        let room = sx + sw - tx - d(12);
        let shift = if self.query.is_empty() {
            0.0
        } else {
            (tw as f32 - room).max(0.0)
        };
        let ty = (sy + (sh - th as f32) / 2.0) as i32;
        let clip = Rect {
            x: tx as u32,
            y: sy as u32,
            w: room.max(0.0) as u32,
            h: sh as u32,
        };
        text.draw(&mut pm, &shown, &st, (tx - shift) as i32, ty, clip);
        let caret_x = if self.query.is_empty() {
            tx
        } else {
            tx + tw as f32 - shift + f
        };
        render::fill_rounded(
            &mut pm,
            caret_x,
            sy + d(11),
            f.max(1.0) * 1.5,
            sh - d(22),
            0.0,
            accent,
        );

        // The rows.
        let top = PAD + FIELD_H + PAD;
        let (lx, lw2) = (d(PAD), d(lw - 2 * PAD));
        let icon_px = d(ICON) as u32;
        if self.rows.is_empty() && !self.query.trim().is_empty() {
            let st = style(dim, body);
            let msg = tr::tr(self.lang, Msg::RunNothing);
            let (_, h) = text.measure(msg, &st);
            let clip = Rect {
                x: lx as u32,
                y: d(top) as u32,
                w: lw2 as u32,
                h: d(ROW_H) as u32,
            };
            text.draw(
                &mut pm,
                msg,
                &st,
                (lx + d(10)) as i32,
                (d(top) + (d(ROW_H) - h as f32) / 2.0) as i32,
                clip,
            );
        }
        let scale = self.scale.get().div_ceil(120);
        for (n, row) in self.rows.iter().enumerate() {
            let y = d(top + n as u32 * ROW_H);
            let rh = d(ROW_H - 2);
            if n == self.selected {
                render::fill_rounded(&mut pm, lx, y, lw2, rh, d(6), Color { a: 0x70, ..accent });
            }
            let (key, names, title, detail): (String, [&str; 2], String, String) = match row {
                Row::Command => (
                    "\0command".into(),
                    ["system-run", "utilities-terminal"],
                    self.query.trim().to_owned(),
                    tr::tr(self.lang, Msg::RunCommand).to_owned(),
                ),
                Row::App(i) => {
                    let app = &self.apps[*i];
                    let detail = if app.entry.generic_name.is_empty() {
                        &app.entry.comment
                    } else {
                        &app.entry.generic_name
                    };
                    (
                        app.id.clone(),
                        [app.entry.icon.as_str(), "application-x-executable"],
                        app.entry.name.clone(),
                        detail.clone(),
                    )
                }
            };
            let image = self.images.entry(key).or_insert_with(|| {
                icons
                    .lookup_any(&names, ICON, scale)
                    .and_then(|p| jantar_xdg::icons::render(&p, icon_px))
            });
            if let Some(img) = image {
                pm.draw_pixmap(
                    (lx + d(8)) as i32,
                    (y + (rh - img.height() as f32) / 2.0) as i32,
                    img.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            let tx = lx + d(8 + ICON + 10);
            let clip = Rect {
                x: tx as u32,
                y: y as u32,
                w: (lx + lw2 - tx - d(8)).max(0.0) as u32,
                h: d(ROW_H) as u32,
            };
            let name_st = style(fg, body);
            let (_, nh) = text.measure(&title, &name_st);
            if detail.is_empty() {
                text.draw(
                    &mut pm,
                    &title,
                    &name_st,
                    tx as i32,
                    (y + (rh - nh as f32) / 2.0) as i32,
                    clip,
                );
            } else {
                let det_st = style(dim, body * 0.85);
                let (_, dh) = text.measure(&detail, &det_st);
                let y0 = y + (rh - (nh + dh) as f32) / 2.0;
                text.draw(&mut pm, &title, &name_st, tx as i32, y0 as i32, clip);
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
                    log::error!("cannot create the run dialog's buffer pool: {e}");
                    return;
                }
            }
        }
        let Some(pool) = self.pool.as_mut() else { return };
        let target = self.scale.target(self.size);
        render::present(pool, self.format, self.layer.wl_surface(), &pm, target, &[]);
    }
}

/// The dialog's height with `rows` rows under the field (logical px).
fn height(rows: usize) -> u32 {
    if rows == 0 {
        PAD + FIELD_H + PAD
    } else {
        PAD + FIELD_H + PAD + rows as u32 * ROW_H + PAD / 2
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

/// The typed text as a program and its arguments (double quotes group words; a leading
/// `~/` is the home folder). None when it is empty or a quote is left open.
pub fn command(typed: &str) -> Option<Vec<String>> {
    let mut args = jantar_xdg::entry::split_args(typed.trim())?;
    if args.is_empty() {
        return None;
    }
    if let Some(rest) = args[0].strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        args[0] = Path::new(&home).join(rest).to_string_lossy().into_owned();
    }
    Some(args)
}

/// Whether `program` can be started: a path to an executable file, or a name found on
/// `PATH`.
fn program_exists(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return runnable(Path::new(program));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir: PathBuf| runnable(&dir.join(program)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(command("  "), None);
        assert_eq!(
            command("foot -e \"htop -d 5\"").expect("a command"),
            ["foot", "-e", "htop -d 5"]
        );
        assert_eq!(command("echo \"open"), None);
        let home = std::env::var("HOME").expect("HOME");
        assert_eq!(
            command("~/bin/x a").expect("a command")[0],
            format!("{home}/bin/x")
        );
    }

    #[test]
    fn programs() {
        assert!(program_exists("sh"));
        assert!(program_exists("/bin/sh"));
        assert!(!program_exists("no-such-program-jantar"));
        assert!(!program_exists("/etc/passwd"));
    }

    #[test]
    fn heights() {
        assert_eq!(height(0), PAD + FIELD_H + PAD);
        assert_eq!(height(2), height(0) + 2 * ROW_H + PAD / 2);
    }
}
