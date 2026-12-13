//! The screensaver: after `[screensaver] after` idle minutes every monitor shows its
//! wallpaper, blurred and dimmed, with the time and the date, until the computer is used
//! again; the screens go off later (`[power] screen_off_after`).
//!
//! The picture is drawn once (and again each minute for the clock) from the small copy of
//! the wallpaper the panel's blur also uses. The "drift" animation moves a few soft lights
//! over it: each light is a subsurface drawn once and only moved, so the compositor does
//! the work and the shell draws nothing per frame.
//!
//! It covers the panel, takes the keyboard (the key that wakes the computer does not reach
//! a window) and hides the pointer. Everything is dropped when it goes away.

use std::time::{Duration, Instant};

use jantar_config::{Color, Lang, Screensaver as Config, ScreensaverAnimation, Theme};
use jantar_ui::{Rect, Style, Text};
use smithay_client_toolkit::{
    reexports::client::{
        QueueHandle,
        protocol::{wl_output::WlOutput, wl_subsurface::WlSubsurface, wl_surface::WlSurface},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{
    FilterQuality, GradientStop, IntSize, Paint, Pixmap, PixmapPaint, Point, RadialGradient, Rect as SkRect,
    SpreadMode, Transform,
};

use crate::loader::SharedBackdrop;
use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};

/// How often the lights move (a low rate: they are slow and soft).
pub const FRAME: Duration = Duration::from_millis(100);
/// Input in the first moment after it shows is not taken as a wish to end it (the hand
/// still on the mouse after "Preview").
const SETTLE: Duration = Duration::from_millis(1000);
/// Lights per monitor.
const LIGHTS: usize = 3;

/// One monitor's screensaver.
pub struct View {
    output: WlOutput,
    layer: LayerSurface,
    pool: Option<SlotPool>,
    /// Logical size, from the compositor.
    size: (u32, u32),
    /// Buffer scale (the output's scale rounded up).
    scale: i32,
    backdrop: Option<SharedBackdrop>,
    configured: bool,
    lights: Vec<Light>,
}

struct Light {
    surface: WlSurface,
    sub: WlSubsurface,
    /// Top left, logical px.
    pos: (f32, f32),
    /// Logical px per second.
    vel: (f32, f32),
    /// Diameter, logical px.
    d: f32,
    /// Holds the light's buffer while it is shown.
    _pool: SlotPool,
}

impl Drop for Light {
    fn drop(&mut self) {
        self.sub.destroy();
        self.surface.destroy();
    }
}

#[derive(Default)]
pub struct Screensaver {
    views: Vec<View>,
    since: Option<Instant>,
    /// The screens went off (or the screen locked): nothing moves.
    paused: bool,
    /// The minute the clock shows, to redraw when it changes.
    minute: Option<i64>,
    seed: u32,
}

impl Screensaver {
    pub fn is_shown(&self) -> bool {
        self.since.is_some()
    }

    /// Past the first moment: input now ends it.
    pub fn settled(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() >= SETTLE)
    }

    /// One of its surfaces (the picture; the lights take no input).
    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.views.iter().any(|v| v.layer.wl_surface() == surface)
    }

    /// Whether frames are wanted now.
    pub fn animating(&self, cfg: &Config) -> bool {
        self.is_shown() && !self.paused && cfg.animation != ScreensaverAnimation::None
    }

    /// Show it on `outputs` (output, its scale in 120ths, the wallpaper's small copy).
    pub fn show(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        outputs: Vec<(WlOutput, u32, Option<SharedBackdrop>)>,
        preview: bool,
    ) {
        self.paused = false;
        if self.is_shown() {
            return;
        }
        self.since = Some(Instant::now());
        self.minute = None;
        self.seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        for (output, scale120, backdrop) in outputs {
            let surface = globals.compositor.create_surface(qh);
            let layer = globals.layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Overlay,
                Some("jantar-screensaver"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            // Over the panel too.
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            layer.commit();
            self.views.push(View {
                output,
                layer,
                pool: None,
                size: (0, 0),
                scale: scale120.div_ceil(120).max(1) as i32,
                backdrop,
                configured: false,
                lights: Vec::new(),
            });
        }
        log::info!(
            "screensaver shown on {} output(s){}",
            self.views.len(),
            if preview { " (preview)" } else { "" }
        );
    }

    /// Take it away (use again, or the settings changed).
    pub fn hide(&mut self) {
        if self.since.take().is_none() {
            return;
        }
        self.views.clear();
        self.paused = false;
        log::info!("screensaver hidden");
    }

    /// The screens went off or the screen locked: stop moving.
    pub fn pause(&mut self) {
        if self.is_shown() && !self.paused {
            self.paused = true;
            log::debug!("screensaver paused");
        }
    }

    /// An output went away, or the compositor closed its surface.
    pub fn output_gone(&mut self, output: &WlOutput) {
        self.views.retain(|v| &v.output != output);
    }

    pub fn closed(&mut self, surface: &WlSurface) {
        self.views.retain(|v| v.layer.wl_surface() != surface);
        if self.views.is_empty() {
            self.hide();
        }
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        surface: &WlSurface,
        size: (u32, u32),
        look: Look,
        text: &mut Text,
    ) {
        let seed = &mut self.seed;
        let Some(view) = self.views.iter_mut().find(|v| v.layer.wl_surface() == surface) else {
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let resized = view.size != size;
        view.size = size;
        view.configured = true;
        view.draw(globals, text, &look);
        if resized && look.cfg.animation == ScreensaverAnimation::Drift {
            view.make_lights(globals, qh, &look, seed);
        }
    }

    /// Each frame: move the lights; each minute: draw the clock again.
    pub fn tick(&mut self, globals: &Globals, look: Look, text: &mut Text, dt: Duration) {
        if !self.is_shown() {
            return;
        }
        let minute = chrono::Local::now().timestamp().div_euclid(60);
        if look.cfg.clock && self.minute.is_some_and(|m| m != minute) {
            for view in self.views.iter_mut().filter(|v| v.configured) {
                view.draw(globals, text, &look);
            }
        }
        self.minute = Some(minute);
        if self.paused {
            return;
        }
        let dt = dt.as_secs_f32().min(0.5);
        for view in self
            .views
            .iter_mut()
            .filter(|v| v.configured && !v.lights.is_empty())
        {
            let (w, h) = (view.size.0 as f32, view.size.1 as f32);
            for l in &mut view.lights {
                for (p, v, max) in [(&mut l.pos.0, &mut l.vel.0, w), (&mut l.pos.1, &mut l.vel.1, h)] {
                    *p += *v * dt;
                    // Half a light may leave the screen, then it turns back.
                    let (lo, hi) = (-l.d / 2.0, max - l.d / 2.0);
                    if *p < lo || *p > hi {
                        *v = -*v;
                        *p = p.clamp(lo, hi);
                    }
                }
                l.sub.set_position(l.pos.0.round() as i32, l.pos.1.round() as i32);
            }
            // The new positions apply with the picture's commit.
            view.layer.wl_surface().commit();
        }
    }

    /// Time until the next tick, if one is wanted.
    pub fn next_tick(&self, cfg: &Config) -> Option<Duration> {
        if !self.is_shown() {
            return None;
        }
        if self.animating(cfg) {
            return Some(FRAME);
        }
        cfg.clock.then(|| {
            let s = chrono::Local::now().timestamp().rem_euclid(60) as u64;
            Duration::from_secs(60 - s) + Duration::from_millis(50)
        })
    }

    pub fn note_minute(&mut self) {
        self.minute = Some(chrono::Local::now().timestamp().div_euclid(60));
    }
}

/// What it looks like (from the configuration).
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub cfg: &'a Config,
    pub theme: &'a Theme,
    /// The wallpaper's color, when there is no picture.
    pub color: Color,
    pub lang: Lang,
}

impl View {
    fn draw(&mut self, globals: &Globals, text: &mut Text, look: &Look) {
        let f = self.scale as f32;
        let (pw, ph) = ((self.size.0 as f32 * f) as u32, (self.size.1 as f32 * f) as u32);
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };
        let c = look.color;
        pm.fill(tiny_skia::Color::from_rgba8(c.r, c.g, c.b, 255));
        if let Some(b) = &self.backdrop
            && let Some(small) = blurred(b)
        {
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            let (sx, sy) = (
                pw as f32 / small.width() as f32,
                ph as f32 / small.height() as f32,
            );
            pm.draw_pixmap(0, 0, small.as_ref(), &paint, Transform::from_scale(sx, sy), None);
        }
        let dim = (look.cfg.dim.get().clamp(0.0, 1.0) * 255.0).round() as u8;
        if let Some(rect) = SkRect::from_xywh(0.0, 0.0, pw as f32, ph as f32) {
            pm.fill_rect(
                rect,
                &solid(Color {
                    a: dim,
                    ..Color::rgb(0, 0, 0)
                }),
                Transform::identity(),
                None,
            );
        }
        if look.cfg.clock {
            clock(&mut pm, text, look);
        }
        let surface = self.layer.wl_surface().clone();
        if self.pool.is_none() {
            match SlotPool::new((pw * ph * 4) as usize, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => {
                    log::error!("screensaver: cannot create shm pool: {e}");
                    return;
                }
            }
        }
        if let Some(pool) = &mut self.pool {
            let format = render::pick_format(&globals.shm);
            render::present(pool, format, &surface, &pm, Target::BufferScale(self.scale), &[]);
        }
    }

    /// The soft lights: a few round glows in warm colors and the accent, each its own
    /// subsurface, drawn once.
    fn make_lights(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, look: &Look, seed: &mut u32) {
        self.lights.clear();
        let Some(sub) = &globals.subcompositor else {
            log::info!("screensaver: no wl_subcompositor, no animation");
            return;
        };
        let parent = self.layer.wl_surface().clone();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let colors = [
            Color::rgb(0xf2, 0xb2, 0x5c),
            look.theme.accent,
            Color::rgb(0xff, 0xf1, 0xdc),
        ];
        let format = render::pick_format(&globals.shm);
        for (i, color) in colors.into_iter().enumerate().take(LIGHTS) {
            let d = (h * [0.55, 0.42, 0.33][i]).round();
            let px = (d * self.scale as f32).round() as u32;
            let Some(pm) = glow(px, color) else { continue };
            let surface = globals.compositor.create_surface(qh);
            let subsurface = sub.get_subsurface(&surface, &parent, qh, Ignore);
            // Clicks and motion belong to the picture under it.
            let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
            surface.set_input_region(Some(&region));
            region.destroy();
            let mut rnd = || {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 17;
                *seed ^= *seed << 5;
                (*seed % 10_000) as f32 / 10_000.0
            };
            let pos = (rnd() * (w - d / 2.0), rnd() * (h - d / 2.0));
            let speed = 14.0 + rnd() * 14.0;
            let angle = rnd() * std::f32::consts::TAU;
            let vel = (speed * angle.cos(), speed * angle.sin());
            subsurface.set_position(pos.0 as i32, pos.1 as i32);
            let mut pool = match SlotPool::new((px * px * 4) as usize, &globals.shm) {
                Ok(pool) => pool,
                Err(e) => {
                    log::error!("screensaver: cannot create shm pool: {e}");
                    continue;
                }
            };
            render::present(
                &mut pool,
                format,
                &surface,
                &pm,
                Target::BufferScale(self.scale),
                &[],
            );
            self.lights.push(Light {
                surface,
                sub: subsurface,
                pos,
                vel,
                d,
                _pool: pool,
            });
        }
        parent.commit();
    }
}

/// The wallpaper's small copy, blurred.
fn blurred(b: &SharedBackdrop) -> Option<Pixmap> {
    let (w, h) = b.size;
    let mut data = b.rgba.clone();
    let r = (w.max(h) / 40).max(2) as usize;
    render::box_blur(&mut data, w as usize, h as usize, r);
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// The time, large, and the date under it, in the middle.
fn clock(pm: &mut Pixmap, text: &mut Text, look: &Look) {
    let now = chrono::Local::now();
    let (w, h) = (pm.width(), pm.height());
    let full = Rect { x: 0, y: 0, w, h };
    let white = Color::rgb(0xff, 0xff, 0xff);
    let time = now.format("%H:%M").to_string();
    let big = Style {
        font: &look.theme.font,
        px: (h as f32 * 0.14).max(24.0),
        color: white,
    };
    let date = jantar_config::full_date(look.lang, now.date_naive());
    let small = Style {
        font: &look.theme.font,
        px: (h as f32 * 0.032).max(12.0),
        color: Color { a: 220, ..white },
    };
    let (tw, th) = text.measure(&time, &big);
    let (dw, dh) = text.measure(&date, &small);
    let top = (h as i32 - (th + dh) as i32) / 2;
    text.draw(pm, &time, &big, (w as i32 - tw as i32) / 2, top, full);
    text.draw(
        pm,
        &date,
        &small,
        (w as i32 - dw as i32) / 2,
        top + th as i32,
        full,
    );
}

/// A round glow `px` wide: `color` at a low opacity in the middle, nothing at the edge.
fn glow(px: u32, color: Color) -> Option<Pixmap> {
    let mut pm = Pixmap::new(px, px)?;
    let r = px as f32 / 2.0;
    let c = |a: u8| tiny_skia::Color::from_rgba8(color.r, color.g, color.b, a);
    let shader = RadialGradient::new(
        Point::from_xy(r, r),
        0.0,
        Point::from_xy(r, r),
        r,
        vec![
            GradientStop::new(0.0, c(70)),
            GradientStop::new(0.45, c(36)),
            GradientStop::new(1.0, c(0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Paint::default()
    };
    pm.fill_rect(
        SkRect::from_xywh(0.0, 0.0, px as f32, px as f32)?,
        &paint,
        Transform::identity(),
        None,
    );
    Some(pm)
}

fn solid(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glow_fades_to_nothing_at_the_edge() {
        let pm = glow(64, Color::rgb(255, 200, 100)).expect("pixmap");
        let at = |x, y| pm.pixel(x, y).expect("pixel").alpha();
        assert!(at(32, 32) > 50);
        assert_eq!(at(0, 0), 0);
        assert!(at(32, 32) > at(48, 32));
    }

    #[test]
    fn the_blurred_copy_keeps_its_size() {
        let b = std::rc::Rc::new(crate::loader::Backdrop {
            size: (40, 20),
            rgba: (0..40 * 20)
                .flat_map(|i| {
                    if i % 2 == 0 {
                        [255, 0, 0, 255]
                    } else {
                        [0, 0, 255, 255]
                    }
                })
                .collect(),
            full: (160, 80),
        });
        let pm = blurred(&b).expect("pixmap");
        assert_eq!((pm.width(), pm.height()), (40, 20));
        // Stripes one pixel wide blend.
        let p = pm.pixel(20, 10).expect("pixel");
        assert!(p.red() > 60 && p.blue() > 60);
    }
}
