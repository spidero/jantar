//! The panel: a layer surface on one edge of an output.

use std::time::Instant;

use jantar_config::{Align, Config, Edge, Length, Panel as PanelConfig};
use jantar_ui::{Ctx, Rect as UiRect, Size, Text, Widget, layout};
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_output::WlOutput, wl_shm::Format},
        },
        protocols::wp::{
            fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
            viewporter::client::wp_viewport::WpViewport,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{Color, Paint, Pixmap, Rect, Transform};

use crate::render::{self, Target};
use crate::shell::{FractionalScale, Globals, Ignore, Shell};

/// Where and how big the panel surface is, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub anchor: Anchor,
    /// Requested surface size; 0 means "stretch between the anchored edges".
    pub width: u32,
    pub height: u32,
    pub exclusive_zone: i32,
    /// Margins (top, right, bottom, left) that place a shorter panel at the start or end.
    pub margin: (i32, i32, i32, i32),
}

/// Compute the panel geometry for an output of logical size `output` (w, h).
pub fn geometry(cfg: &PanelConfig, output: (u32, u32)) -> Geometry {
    let thickness = cfg.size.get();
    let horizontal = cfg.edge.is_horizontal();
    let edge_len = if horizontal { output.0 } else { output.1 };
    // Length along the edge; `None` = full edge (stretch with both side anchors).
    let along = match cfg.length {
        Length::Percent(p) if p >= 100.0 => None,
        Length::Percent(p) => Some(((edge_len as f32) * p / 100.0).round().max(1.0) as u32),
        Length::Px(px) if px >= edge_len && edge_len > 0 => None,
        Length::Px(px) => Some(px),
    };
    let edge_anchor = match cfg.edge {
        Edge::Bottom => Anchor::BOTTOM,
        Edge::Top => Anchor::TOP,
        Edge::Left => Anchor::LEFT,
        Edge::Right => Anchor::RIGHT,
    };
    let (start, end) = if horizontal {
        (Anchor::LEFT, Anchor::RIGHT)
    } else {
        (Anchor::TOP, Anchor::BOTTOM)
    };
    // The exclusive zone only works when the surface is anchored to its edge alone or to
    // the edge and both perpendicular edges (not to a corner). So a shorter panel at the
    // start/end is anchored to all three, stretched (length 0) and shortened by a margin:
    // with a fixed length and both side anchors wlroots centers it and ignores margins.
    let rest = along.map_or(0, |l| edge_len.saturating_sub(l)) as i32;
    let (side, len, before, after) = match (along, cfg.align) {
        (None, _) => (start | end, 0, 0, 0),
        (Some(_), Align::Start) => (start | end, 0, 0, rest),
        (Some(_), Align::End) => (start | end, 0, rest, 0),
        // Anchoring only the edge centers the surface along it.
        (Some(l), Align::Center) => (Anchor::empty(), l, 0, 0),
    };
    let margin = if horizontal {
        (0, after, 0, before)
    } else {
        (before, 0, after, 0)
    };
    let (width, height) = if horizontal {
        (len, thickness)
    } else {
        (thickness, len)
    };
    Geometry {
        anchor: edge_anchor | side,
        width,
        height,
        exclusive_zone: thickness as i32,
        margin,
    }
}

pub struct Panel {
    pub layer: LayerSurface,
    geom: Geometry,
    size: (u32, u32),
    /// Scale in 1/120 units (wp_fractional_scale_v1), e.g. 180 = 1.5.
    scale120: u32,
    /// Present when the compositor supports fractional scaling (with wp_viewporter);
    /// then the buffer is rendered at the exact device size and mapped by the viewport.
    fractional: Option<(WpFractionalScaleV1, WpViewport)>,
    configured: bool,
    pool: Option<SlotPool>,
    format: Format,
    widgets: Vec<Box<dyn Widget>>,
    /// Where each widget was drawn last time (buffer pixels), to damage only what changed.
    rects: Vec<UiRect>,
}

/// What drawing needs from the shell.
pub struct Env<'a> {
    pub globals: &'a Globals,
    pub text: &'a mut Text,
    pub config: &'a Config,
}

/// Padding at both ends of the panel and spacing between widgets (logical px).
const PADDING: u32 = 4;
const SPACING: u32 = 6;

impl Panel {
    pub fn new(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        output: &WlOutput,
        geom: Geometry,
        scale: i32,
        widgets: Vec<Box<dyn Widget>>,
    ) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let layer = globals.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some("jantar-panel"),
            Some(output),
        );
        let fractional = match (&globals.fractional_scale, &globals.viewporter) {
            (Some(manager), Some(viewporter)) => {
                let surface = layer.wl_surface();
                Some((
                    manager.get_fractional_scale(surface, qh, FractionalScale),
                    viewporter.get_viewport(surface, qh, Ignore),
                ))
            }
            _ => None,
        };
        let panel = Self {
            layer,
            geom,
            size: (0, 0),
            scale120: scale.max(1) as u32 * 120,
            fractional,
            configured: false,
            pool: None,
            format: render::pick_format(&globals.shm),
            widgets,
            rects: Vec::new(),
        };
        panel.apply_geometry(geom);
        panel
    }

    /// Send a new geometry when it differs from the current one; takes effect on the next
    /// configure.
    pub fn set_geometry(&mut self, geom: Geometry) {
        if geom != self.geom {
            self.geom = geom;
            self.apply_geometry(geom);
        }
    }

    fn apply_geometry(&self, geom: Geometry) {
        self.layer.set_anchor(geom.anchor);
        self.layer.set_size(geom.width, geom.height);
        self.layer.set_exclusive_zone(geom.exclusive_zone);
        let (top, right, bottom, left) = geom.margin;
        self.layer.set_margin(top, right, bottom, left);
        self.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        self.layer.commit();
    }

    /// Apply a reloaded config: new widgets and geometry, then redraw. A size change also
    /// brings a configure, which redraws again at the new size.
    pub fn reconfigure(&mut self, env: &mut Env, geom: Geometry, widgets: Vec<Box<dyn Widget>>) {
        self.widgets = widgets;
        self.set_geometry(geom);
        if self.configured {
            self.draw(env);
        }
    }

    /// Integer scale from wl_surface; ignored when fractional scaling is in use.
    pub fn set_scale(&mut self, env: &mut Env, scale: i32) {
        if self.fractional.is_none() {
            self.set_scale120(env, scale.max(1) as u32 * 120);
        }
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.fractional.as_ref().is_some_and(|(f, _)| f == obj)
    }

    /// Preferred scale in 1/120 units (from wp_fractional_scale_v1 or integer * 120).
    pub fn set_scale120(&mut self, env: &mut Env, scale120: u32) {
        let scale120 = scale120.max(1);
        if scale120 != self.scale120 {
            self.scale120 = scale120;
            if self.configured {
                self.draw(env);
            }
        }
    }

    pub fn configure(&mut self, env: &mut Env, size: (u32, u32)) {
        // labwc re-sends the same configure after our commits; only redraw on a change.
        if self.configured && size == self.size {
            return;
        }
        self.size = size;
        self.configured = true;
        self.draw(env);
    }

    /// Earliest time any widget wants to update.
    pub fn next_update(&self) -> Option<Instant> {
        self.widgets.iter().filter_map(|w| w.next_update()).min()
    }

    /// The wall clock jumped (resume, NTP, manual change): refresh every time-based widget
    /// now instead of waiting for its old timer, and redraw.
    pub fn time_changed(&mut self, env: &mut Env, now: Instant) {
        for w in &mut self.widgets {
            if w.next_update().is_some() {
                w.update(now);
            }
        }
        if self.configured {
            self.draw(env);
        }
    }

    /// Let due widgets update; redraw when any changed.
    pub fn update(&mut self, env: &mut Env, now: Instant) {
        let mut changed = Vec::new();
        for (i, w) in self.widgets.iter_mut().enumerate() {
            if w.next_update().is_some_and(|t| t <= now) && w.update(now) {
                changed.push(i);
            }
        }
        if !changed.is_empty() && self.configured {
            self.redraw(env, Some(&changed));
        }
    }

    /// Draw everything and damage the whole surface.
    pub fn draw(&mut self, env: &mut Env) {
        self.redraw(env, None);
    }

    /// Draw the panel. With `changed`, only those widgets' areas are reported as damaged,
    /// as long as the layout stayed the same (e.g. the clock text kept its width).
    fn redraw(&mut self, env: &mut Env, changed: Option<&[usize]>) {
        let cfg = &env.config.panel;
        let theme = &env.config.theme;
        let (w, h) = self.size;
        let f = self.scale120 as f32 / 120.0;
        // Logical -> device pixels.
        let px = |v: u32| (v as f32 * f).round() as u32;
        let Some(mut pm) = Pixmap::new(px(w), px(h)) else {
            return;
        };
        let bg = theme.background;
        let alpha = (f32::from(bg.a) * cfg.opacity.get()).round() as u8;
        pm.fill(Color::from_rgba8(bg.r, bg.g, bg.b, alpha));

        // Accent line on the side facing the screen center.
        let line = (2.0 * f).round().max(1.0);
        let (pw, ph) = (pm.width() as f32, pm.height() as f32);
        let rect = match cfg.edge {
            Edge::Bottom => Rect::from_xywh(0.0, 0.0, pw, line),
            Edge::Top => Rect::from_xywh(0.0, ph - line, pw, line),
            Edge::Left => Rect::from_xywh(pw - line, 0.0, line, ph),
            Edge::Right => Rect::from_xywh(0.0, 0.0, line, ph),
        };
        if let Some(rect) = rect {
            let mut paint = Paint::default();
            let a = theme.accent;
            paint.set_color_rgba8(a.r, a.g, a.b, a.a);
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }

        // Widgets along the main axis.
        let horizontal = cfg.edge.is_horizontal();
        let (main, cross) = if horizontal { (w, h) } else { (h, w) };
        let mut ctx = Ctx {
            text: env.text,
            theme,
            scale: f,
            horizontal,
            thickness: cross,
        };
        let sizes: Vec<Size> = self.widgets.iter_mut().map(|wd| wd.size(&mut ctx)).collect();
        let slots = layout(&sizes, main, PADDING, SPACING);
        let mut rects = Vec::with_capacity(slots.len());
        for (wd, (start, len)) in self.widgets.iter_mut().zip(slots) {
            if len == 0 {
                rects.push(UiRect::default());
                continue;
            }
            // Round both ends so neighbouring widgets never overlap or leave gaps.
            let (a, b) = (px(start), px(start + len));
            let r = if horizontal {
                UiRect {
                    x: a,
                    y: 0,
                    w: b - a,
                    h: pm.height(),
                }
            } else {
                UiRect {
                    x: 0,
                    y: a,
                    w: pm.width(),
                    h: b - a,
                }
            };
            wd.draw(&mut ctx, &mut pm, r);
            rects.push(r);
        }
        let damage: Vec<UiRect> = match changed {
            Some(idx) if rects == self.rects => idx.iter().filter_map(|&i| rects.get(i).copied()).collect(),
            _ => Vec::new(),
        };
        // Forget the layout until this frame is really on screen; a failed present must
        // lead to full damage next time.
        self.rects.clear();

        let len = (pm.width() * pm.height() * 4) as usize;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new(len, &env.globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::error!("panel: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let target = match &self.fractional {
            Some((_, viewport)) => Target::Viewport(viewport, (w, h)),
            None => Target::BufferScale((self.scale120 / 120) as i32),
        };
        if !render::present(pool, self.format, self.layer.wl_surface(), &pm, target, &damage) {
            return;
        }
        self.rects = rects;
        log::debug!(
            "panel drawn {w}x{h} scale {f} buffer {}x{}, damage {}{}",
            pm.width(),
            pm.height(),
            if damage.is_empty() {
                "full".to_owned()
            } else {
                damage
                    .iter()
                    .map(|r| format!("{}x{}+{}+{}", r.w, r.h, r.x, r.y))
                    .collect::<Vec<_>>()
                    .join(" ")
            },
            if self.fractional.is_some() {
                " (fractional)"
            } else {
                ""
            }
        );
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some((fractional, viewport)) = self.fractional.take() {
            fractional.destroy();
            viewport.destroy();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(edge: Edge, length: Length, align: Align) -> PanelConfig {
        PanelConfig {
            edge,
            length,
            align,
            ..PanelConfig::default()
        }
    }

    const OUT: (u32, u32) = (1920, 1080);

    #[test]
    fn full_width_bottom() {
        let g = geometry(&cfg(Edge::Bottom, Length::Percent(100.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!((g.width, g.height), (0, 40));
        assert_eq!(g.exclusive_zone, 40);
    }

    #[test]
    fn full_height_left() {
        let g = geometry(&cfg(Edge::Left, Length::Percent(100.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM);
        assert_eq!((g.width, g.height), (40, 0));
    }

    #[test]
    fn half_width_centered_top() {
        let g = geometry(&cfg(Edge::Top, Length::Percent(50.0), Align::Center), OUT);
        assert_eq!(g.anchor, Anchor::TOP);
        assert_eq!((g.width, g.height), (960, 40));
    }

    #[test]
    fn pixels_aligned_end_right() {
        let g = geometry(&cfg(Edge::Right, Length::Px(600), Align::End), OUT);
        // Not a corner anchor: the exclusive zone must stay effective.
        assert_eq!(g.anchor, Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM);
        assert_eq!((g.width, g.height), (40, 0));
        assert_eq!(g.margin, (480, 0, 0, 0));
        assert_eq!(g.exclusive_zone, 40);
    }

    #[test]
    fn half_width_aligned_start_bottom() {
        let g = geometry(&cfg(Edge::Bottom, Length::Percent(50.0), Align::Start), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(g.width, 0);
        assert_eq!(g.margin, (0, 960, 0, 0));
    }

    #[test]
    fn pixels_longer_than_edge_stretch() {
        let g = geometry(&cfg(Edge::Bottom, Length::Px(5000), Align::Start), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(g.width, 0);
    }
}
