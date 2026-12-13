//! Screenshots (the Print key): the whole screen, or an area chosen on a dimmed overlay
//! (a click without dragging takes that monitor). grim takes the picture; it goes to
//! `$XDG_PICTURES_DIR/<Screenshots>/` and, with wl-copy, to the clipboard. A window
//! alone cannot be taken: labwc offers no capture of single windows.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jantar_config::Theme;
use jantar_ui::{Rect, Style, Text};
use smithay_client_toolkit::{
    reexports::{
        calloop::channel::Sender,
        client::{
            QueueHandle,
            protocol::{wl_output::WlOutput, wl_shm::Format, wl_surface::WlSurface},
        },
    },
    seat::keyboard::{KeyEvent, Keysym},
    seat::pointer::{PointerEvent, PointerEventKind},
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{BlendMode, Paint, Pixmap, Stroke, Transform};

use crate::render::{self, Target};
use crate::shell::{Globals, Shell};

/// A drag shorter than this (logical px) is a click: the monitor under it.
const CLICK: f64 = 4.0;
/// The overlay is drawn at most this often while the pointer moves.
pub const FRAME: Duration = Duration::from_millis(16);
/// The preview in the notification (px, the longer side).
const THUMB: u32 = 96;

/// A rectangle in the layout's logical coordinates (as grim's `-g` takes it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    fn geometry(self) -> String {
        format!("{},{} {}x{}", self.x, self.y, self.w, self.h)
    }
}

/// A screenshot taken: where it is, whether it is on the clipboard, a preview (RGBA).
#[derive(Debug)]
pub struct Shot {
    pub path: PathBuf,
    pub copied: bool,
    pub thumb: Option<(u32, u32, Vec<u8>)>,
}

/// Where the next screenshot goes: `<dir>/Screenshot_<date>_<time>.png` (a number is
/// added when that name is taken). The file is created empty here, so two screenshots
/// in the same second never get the same name.
fn reserve(dir: &Path, now: chrono::NaiveDateTime) -> std::io::Result<PathBuf> {
    let stem = format!("Screenshot_{}", now.format("%Y-%m-%d_%H-%M-%S"));
    let mut path = dir.join(format!("{stem}.png"));
    let mut n = 2;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                path = dir.join(format!("{stem}_{n}.png"));
                n += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Take the screenshot (all monitors, or `area`) into a new file in `dir`, in a thread;
/// the result comes through `tx`.
pub fn take(area: Option<Area>, dir: PathBuf, tx: Sender<Result<Shot, String>>) {
    let worker = std::thread::Builder::new()
        .name("jantar-screenshot".into())
        .spawn(move || {
            let _ = tx.send(capture(area, &dir));
        });
    if let Err(e) = worker {
        log::error!("screenshot: cannot start a thread: {e}");
    }
}

fn capture(area: Option<Area>, dir: &Path) -> Result<Shot, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path =
        &reserve(dir, chrono::Local::now().naive_local()).map_err(|e| format!("{}: {e}", dir.display()))?;
    log::info!("screenshot: {area:?} to {}", path.display());
    let shot = grim(area, path);
    if shot.is_err() {
        let _ = std::fs::remove_file(path);
    }
    shot
}

fn grim(area: Option<Area>, path: &Path) -> Result<Shot, String> {
    let mut grim = Command::new("grim");
    if let Some(a) = area {
        grim.arg("-g").arg(a.geometry());
    }
    let out = grim
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "grim is not installed".to_string(),
            _ => format!("grim: {e}"),
        })?;
    if !out.status.success() {
        return Err(format!("grim: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(Shot {
        path: path.to_path_buf(),
        copied: copy(path),
        thumb: thumbnail(path),
    })
}

/// Put the picture on the clipboard with wl-copy (it stays in the background serving it).
fn copy(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let copied = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match copied {
        Ok(s) => s.success(),
        Err(e) => {
            log::debug!("screenshot: no clipboard: wl-copy: {e}");
            false
        }
    }
}

fn thumbnail(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::open(path).ok()?.thumbnail(THUMB, THUMB).into_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}

/// A monitor for the overlay: the output, its place in the layout, its logical size and
/// its scale (in 120ths).
pub type Monitor = (WlOutput, (i32, i32), (u32, u32), u32);

/// What the area overlay ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Take(Area),
    Cancel,
}

/// The overlay on one monitor.
struct Part {
    layer: LayerSurface,
    /// Where the monitor is in the layout and its logical size.
    origin: (i32, i32),
    size: (u32, u32),
    scale: i32,
    configured: bool,
    pool: Option<SlotPool>,
}

/// Choosing an area: a dimmed overlay on every monitor, the chosen area clear.
pub struct Select {
    parts: Vec<Part>,
    format: Format,
    /// Where the drag started and where the pointer is (layout coordinates).
    start: Option<(f64, f64)>,
    at: (f64, f64),
    hint: String,
    last_draw: Instant,
    /// The pointer moved since the last drawing.
    pub dirty: bool,
}

impl Select {
    /// Overlays on `outputs`.
    pub fn new(globals: &Globals, qh: &QueueHandle<Shell>, outputs: Vec<Monitor>, hint: String) -> Self {
        let parts = outputs
            .into_iter()
            .map(|(output, origin, size, scale120)| {
                let surface = globals.compositor.create_surface(qh);
                let layer = globals.layer_shell.create_layer_surface(
                    qh,
                    surface,
                    Layer::Overlay,
                    Some("jantar-screenshot"),
                    Some(&output),
                );
                layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
                // Over the panel too.
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
                layer.commit();
                Part {
                    layer,
                    origin,
                    size,
                    scale: scale120.div_ceil(120).max(1) as i32,
                    configured: false,
                    pool: None,
                }
            })
            .collect();
        Self {
            parts,
            format: render::pick_format(&globals.shm),
            start: None,
            at: (0.0, 0.0),
            hint,
            last_draw: Instant::now(),
            dirty: false,
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.parts.iter().any(|p| p.layer.wl_surface() == surface)
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        surface: &WlSurface,
        size: (u32, u32),
    ) {
        let Some(i) = self.parts.iter().position(|p| p.layer.wl_surface() == surface) else {
            return;
        };
        let part = &mut self.parts[i];
        if size.0 > 0 && size.1 > 0 {
            part.size = size;
        }
        part.configured = true;
        if part.pool.is_none() {
            let (w, h) = part.size;
            let bytes = (w * h * 4) as usize * (part.scale * part.scale) as usize;
            match SlotPool::new(bytes, &globals.shm) {
                Ok(p) => part.pool = Some(p),
                Err(e) => log::error!("screenshot: cannot create shm pool: {e}"),
            }
        }
        self.draw_part(i, text, theme);
    }

    /// The chosen area (layout coordinates), when dragging.
    fn area(&self) -> Option<Area> {
        let (sx, sy) = self.start?;
        let (ax, ay) = self.at;
        let (x0, y0) = (sx.min(ax).floor(), sy.min(ay).floor());
        let (x1, y1) = (sx.max(ax).ceil(), sy.max(ay).ceil());
        Some(Area {
            x: x0 as i32,
            y: y0 as i32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        })
    }

    /// The monitor at layout point `p`, whole.
    fn monitor_at(&self, p: (f64, f64)) -> Option<Area> {
        self.parts.iter().find_map(|part| {
            let (x, y) = (f64::from(part.origin.0), f64::from(part.origin.1));
            let inside = (x..x + f64::from(part.size.0)).contains(&p.0)
                && (y..y + f64::from(part.size.1)).contains(&p.1);
            inside.then_some(Area {
                x: part.origin.0,
                y: part.origin.1,
                w: part.size.0,
                h: part.size.1,
            })
        })
    }

    /// A pointer event on one of the overlays.
    pub fn pointer(&mut self, ev: &PointerEvent) -> Option<Outcome> {
        let part = self.parts.iter().find(|p| p.layer.wl_surface() == &ev.surface)?;
        let p = (
            f64::from(part.origin.0) + ev.position.0,
            f64::from(part.origin.1) + ev.position.1,
        );
        match ev.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                self.at = p;
                self.dirty |= self.start.is_some();
                None
            }
            PointerEventKind::Press { button: 0x110, .. } => {
                self.start = Some(p);
                self.at = p;
                self.dirty = true;
                None
            }
            // Any other button: cancel.
            PointerEventKind::Press { .. } => Some(Outcome::Cancel),
            PointerEventKind::Release { button: 0x110, .. } => {
                let start = self.start.take()?;
                self.at = p;
                let dragged = (p.0 - start.0).abs().max((p.1 - start.1).abs()) >= CLICK;
                self.start = Some(start);
                let area = if dragged { self.area() } else { self.monitor_at(p) };
                self.start = None;
                Some(area.map_or(Outcome::Cancel, Outcome::Take))
            }
            _ => None,
        }
    }

    pub fn key(ev: &KeyEvent) -> Option<Outcome> {
        (ev.keysym == Keysym::Escape).then_some(Outcome::Cancel)
    }

    /// Draw after pointer motion, unless the last drawing was too recent (then the
    /// caller asks again after [`FRAME`]); true when drawn.
    pub fn draw_if_due(&mut self, text: &mut Text, theme: &Theme) -> bool {
        if !self.dirty {
            return true;
        }
        if self.last_draw.elapsed() < FRAME {
            return false;
        }
        self.dirty = false;
        for i in 0..self.parts.len() {
            self.draw_part(i, text, theme);
        }
        true
    }

    fn draw_part(&mut self, i: usize, text: &mut Text, theme: &Theme) {
        self.last_draw = Instant::now();
        let area = self.area();
        let hint = self.hint.clone();
        let format = self.format;
        let part = &mut self.parts[i];
        if !part.configured {
            return;
        }
        let f = part.scale as f32;
        let Some(mut pm) = Pixmap::new((part.size.0 as f32 * f) as u32, (part.size.1 as f32 * f) as u32)
        else {
            return;
        };
        pm.fill(tiny_skia::Color::from_rgba8(0, 0, 0, 90));
        let st = Style {
            font: &theme.font,
            px: theme.font_size.get() as f32 * f * 1.15,
            color: jantar_config::Color::rgb(255, 255, 255),
        };
        let full = Rect {
            x: 0,
            y: 0,
            w: pm.width(),
            h: pm.height(),
        };
        match area {
            Some(a) => {
                // The area in this monitor's surface coordinates.
                let x = (a.x - part.origin.0) as f32 * f;
                let y = (a.y - part.origin.1) as f32 * f;
                let (w, h) = (a.w as f32 * f, a.h as f32 * f);
                if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w.max(1.0), h.max(1.0)) {
                    let clear = Paint {
                        blend_mode: BlendMode::Clear,
                        ..Paint::default()
                    };
                    pm.fill_rect(r, &clear, Transform::identity(), None);
                    let c = theme.accent;
                    let mut paint = Paint::default();
                    paint.set_color_rgba8(c.r, c.g, c.b, 255);
                    let stroke = Stroke {
                        width: 2.0 * f,
                        ..Stroke::default()
                    };
                    let path = tiny_skia::PathBuilder::from_rect(r);
                    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    // The size, under the area (above it at the bottom edge).
                    let label = format!("{} × {}", a.w, a.h);
                    let (tw, th) = text.measure(&label, &st);
                    let pad = (6.0 * f) as i32;
                    let lx = (x as i32).max(pad);
                    let below = (y + h) as i32 + pad;
                    let ly = if below + th as i32 + pad < pm.height() as i32 {
                        below
                    } else {
                        (y as i32 - th as i32 - pad).max(pad)
                    };
                    if let Some(bg) = render::rounded_path(
                        (lx - pad) as f32,
                        (ly - pad / 2) as f32,
                        (tw as i32 + 2 * pad) as f32,
                        (th as i32 + pad) as f32,
                        4.0 * f,
                    ) {
                        let mut p = Paint::default();
                        p.set_color_rgba8(0, 0, 0, 170);
                        p.anti_alias = true;
                        pm.fill_path(&bg, &p, tiny_skia::FillRule::Winding, Transform::identity(), None);
                    }
                    text.draw(&mut pm, &label, &st, lx, ly, full);
                }
            }
            None => {
                let (tw, th) = text.measure(&hint, &st);
                let x = (pm.width() as i32 - tw as i32) / 2;
                let y = (pm.height() as i32 - th as i32) / 2;
                text.draw(&mut pm, &hint, &st, x, y, full);
            }
        }
        let surface = part.layer.wl_surface().clone();
        if let Some(pool) = &mut part.pool {
            render::present(pool, format, &surface, &pm, Target::BufferScale(part.scale), &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_do_not_clash() {
        let dir = std::env::temp_dir().join(format!("jantar-shots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 13)
            .and_then(|d| d.and_hms_opt(1, 2, 3))
            .expect("a date");
        let first = reserve(&dir, now).expect("reserved");
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some("Screenshot_2026-12-13_01-02-03.png")
        );
        let second = reserve(&dir, now).expect("reserved");
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("Screenshot_2026-12-13_01-02-03_2.png")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn geometry_for_grim() {
        let a = Area {
            x: -10,
            y: 20,
            w: 300,
            h: 200,
        };
        assert_eq!(a.geometry(), "-10,20 300x200");
    }
}
