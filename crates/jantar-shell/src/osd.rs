//! The on-screen display for the volume and brightness keys: a small card near the
//! bottom of the main monitor with an icon, a bar and the level, gone after a moment.
//! It takes no input (clicks go through) and no keyboard.

use jantar_config::{Color, Theme};
use jantar_ui::{Rect, Style, Text};
use smithay_client_toolkit::{
    reexports::client::{
        QueueHandle,
        protocol::{wl_output::WlOutput, wl_shm::Format, wl_surface::WlSurface},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{FillRule, Paint, Pixmap, Transform};

use crate::render::{self, Target};
use crate::shell::{Globals, Ignore, Shell};

/// Logical px.
const WIDTH: u32 = 300;
const HEIGHT: u32 = 60;
const PAD: u32 = 18;
const ICON: u32 = 28;
const PERCENT_W: u32 = 52;
const BAR_H: f32 = 6.0;
/// Above the panel (the compositor keeps the card off its exclusive zone).
const MARGIN: i32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Volume { muted: bool },
    Brightness,
}

pub struct Osd {
    surface: Option<LayerSurface>,
    output: Option<WlOutput>,
    scale: i32,
    pool: Option<SlotPool>,
    format: Format,
    configured: bool,
    shown: Option<(Kind, u32)>,
}

impl Osd {
    pub fn new(globals: &Globals) -> Self {
        Self {
            surface: None,
            output: None,
            scale: 1,
            pool: None,
            format: render::pick_format(&globals.shm),
            configured: false,
            shown: None,
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.surface.as_ref().is_some_and(|s| s.wl_surface() == surface)
    }

    pub fn is_on(&self, output: &WlOutput) -> bool {
        self.output.as_ref() == Some(output)
    }

    /// Show `kind` at `level` percent on `output` (the main monitor; its scale in 120ths).
    pub fn show(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        text: &mut Text,
        theme: &Theme,
        (kind, level): (Kind, u32),
        output: Option<(&WlOutput, u32)>,
    ) {
        let level = level.min(100);
        if self.surface.is_some() && self.shown == Some((kind, level)) {
            return;
        }
        self.shown = Some((kind, level));
        if let Some((out, scale120)) = output {
            self.scale = scale120.div_ceil(120).max(1) as i32;
            if self.output.as_ref() != Some(out) {
                self.surface = None;
                self.output = Some(out.clone());
            }
        }
        if self.pool.is_none() {
            match SlotPool::new(u64::from(WIDTH * HEIGHT * 4) as usize, &globals.shm) {
                Ok(p) => self.pool = Some(p),
                Err(e) => log::error!("osd: cannot create shm pool: {e}"),
            }
        }
        log::debug!("osd shown: {kind:?} {level}%");
        if self.surface.is_none() {
            let surface = globals.compositor.create_surface(qh);
            // Clicks go through to what is below.
            let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
            surface.set_input_region(Some(&region));
            region.destroy();
            let layer = globals.layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Overlay,
                Some("jantar-osd"),
                self.output.as_ref(),
            );
            layer.set_anchor(Anchor::BOTTOM);
            layer.set_margin(0, 0, MARGIN, 0);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_size(WIDTH, HEIGHT);
            layer.commit();
            self.surface = Some(layer);
            self.configured = false;
        } else if self.configured {
            self.draw(text, theme);
        }
    }

    /// Take the card away (its time is up).
    pub fn hide(&mut self) {
        if self.surface.take().is_some() {
            log::debug!("osd hidden");
        }
        self.configured = false;
    }

    /// The compositor closed the surface or its output went.
    pub fn closed(&mut self) {
        self.surface = None;
        self.output = None;
        self.configured = false;
    }

    pub fn configure(&mut self, text: &mut Text, theme: &Theme) {
        self.configured = true;
        self.draw(text, theme);
    }

    fn draw(&mut self, text: &mut Text, theme: &Theme) {
        let (Some(layer), Some((kind, level))) = (&self.surface, self.shown) else {
            return;
        };
        let surface = layer.wl_surface().clone();
        let f = self.scale as f32;
        let s = |v: f32| v * f;
        let Some(mut pm) = Pixmap::new((WIDTH as f32 * f) as u32, (HEIGHT as f32 * f) as u32) else {
            return;
        };
        let (fg, bg, accent) = (theme.foreground, theme.background, theme.accent);
        if let Some(path) =
            render::rounded_path(0.5, 0.5, s(WIDTH as f32) - 1.0, s(HEIGHT as f32) - 1.0, s(12.0))
        {
            pm.fill_path(
                &path,
                &paint(Color { a: 235, ..bg }),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        // The icon.
        let (cx, cy) = (s((PAD + ICON / 2) as f32), s(HEIGHT as f32 / 2.0));
        let u = s(ICON as f32) / 14.0;
        let dim = Color { a: 140, ..fg };
        match kind {
            Kind::Brightness => crate::widgets::volume::sun(&mut pm, cx, cy, u, skia(fg)),
            Kind::Volume { muted } => {
                let c = if muted { dim } else { fg };
                crate::widgets::volume::speaker(&mut pm, cx + 1.5 * u, cy, u, skia(c));
                if muted {
                    crate::widgets::volume::cross(&mut pm, cx + 5.0 * u, cy, u, skia(accent));
                } else {
                    crate::widgets::volume::wave(&mut pm, cx + 1.5 * u, cy, 3.5 * u, u, skia(c));
                }
            }
        }
        // The bar.
        let (l, r) = (s((PAD + ICON + 14) as f32), s((WIDTH - PAD - PERCENT_W) as f32));
        let h = s(BAR_H);
        let at = l + (r - l) * level as f32 / 100.0;
        let fill = if kind == (Kind::Volume { muted: true }) {
            dim
        } else {
            accent
        };
        for (w, c) in [(r - l, Color { a: 50, ..fg }), ((at - l).max(h), fill)] {
            if let Some(path) = render::rounded_path(l, cy - h / 2.0, w, h, h / 2.0) {
                pm.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
            }
        }
        // The level.
        let st = Style {
            font: &theme.font,
            px: theme.font_size.get() as f32 * f,
            color: fg,
        };
        let label = format!("{level}%");
        let (tw, th) = text.measure(&label, &st);
        let full = Rect {
            x: 0,
            y: 0,
            w: pm.width(),
            h: pm.height(),
        };
        let x = s((WIDTH - PAD) as f32).round() as i32 - tw as i32;
        let y = cy.round() as i32 - th as i32 / 2;
        text.draw(&mut pm, &label, &st, x, y, full);
        let Some(pool) = &mut self.pool else { return };
        render::present(
            pool,
            self.format,
            &surface,
            &pm,
            Target::BufferScale(self.scale),
            &[],
        );
    }
}

fn skia(c: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.r, c.g, c.b, c.a)
}

fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p.anti_alias = true;
    p
}
