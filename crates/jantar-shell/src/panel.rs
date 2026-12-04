//! The panel: a layer surface on one edge of an output.

use jantar_config::{Align, Edge, Length, Panel as PanelConfig, Theme};
use smithay_client_toolkit::{
    reexports::client::{
        QueueHandle,
        protocol::{wl_output::WlOutput, wl_shm::Format},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{Color, Paint, Pixmap, Rect, Transform};

use crate::render;
use crate::shell::{Globals, Shell};

/// Where and how big the panel surface is, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub anchor: Anchor,
    /// Requested surface size; 0 means "stretch between the anchored edges".
    pub width: u32,
    pub height: u32,
    pub exclusive_zone: i32,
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
    let side = match (along, cfg.align) {
        (None, _) => start | end,
        (Some(_), Align::Start) => start,
        (Some(_), Align::End) => end,
        // Anchoring only the edge centers the surface along it.
        (Some(_), Align::Center) => Anchor::empty(),
    };
    let len = along.unwrap_or(0);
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
    }
}

pub struct Panel {
    pub layer: LayerSurface,
    size: (u32, u32),
    scale: i32,
    configured: bool,
    pool: Option<SlotPool>,
    format: Format,
}

impl Panel {
    pub fn new(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        output: &WlOutput,
        geom: Geometry,
        scale: i32,
    ) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let layer = globals.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some("jantar-panel"),
            Some(output),
        );
        let panel = Self {
            layer,
            size: (0, 0),
            scale: scale.max(1),
            configured: false,
            pool: None,
            format: render::pick_format(&globals.shm),
        };
        panel.apply_geometry(geom);
        panel
    }

    /// Send a new geometry (e.g. after a config change); takes effect on the next configure.
    pub fn apply_geometry(&self, geom: Geometry) {
        self.layer.set_anchor(geom.anchor);
        self.layer.set_size(geom.width, geom.height);
        self.layer.set_exclusive_zone(geom.exclusive_zone);
        self.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        self.layer.commit();
    }

    pub fn set_scale(&mut self, globals: &Globals, scale: i32, theme: &Theme, cfg: &PanelConfig) {
        let scale = scale.max(1);
        if scale != self.scale {
            self.scale = scale;
            if self.configured {
                self.draw(globals, theme, cfg);
            }
        }
    }

    pub fn configure(&mut self, globals: &Globals, size: (u32, u32), theme: &Theme, cfg: &PanelConfig) {
        self.size = size;
        self.configured = true;
        self.draw(globals, theme, cfg);
    }

    pub fn draw(&mut self, globals: &Globals, theme: &Theme, cfg: &PanelConfig) {
        let (w, h) = self.size;
        let s = self.scale as u32;
        let Some(mut pm) = Pixmap::new(w * s, h * s) else {
            return;
        };
        let bg = theme.background;
        let alpha = (f32::from(bg.a) * cfg.opacity.get()).round() as u8;
        pm.fill(Color::from_rgba8(bg.r, bg.g, bg.b, alpha));

        // Accent line on the side facing the screen center.
        let line = 2.0 * s as f32;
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

        let len = (w * s * h * s * 4) as usize;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new(len, &globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::error!("panel: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        render::present(pool, self.format, self.layer.wl_surface(), &pm, self.scale);
        log::debug!("panel drawn {w}x{h} scale {}", self.scale);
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
        assert_eq!(g.anchor, Anchor::RIGHT | Anchor::BOTTOM);
        assert_eq!((g.width, g.height), (40, 600));
    }

    #[test]
    fn pixels_longer_than_edge_stretch() {
        let g = geometry(&cfg(Edge::Bottom, Length::Px(5000), Align::Start), OUT);
        assert_eq!(g.anchor, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(g.width, 0);
    }
}
