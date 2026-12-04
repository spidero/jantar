//! Wallpaper: one background layer surface per output.
//!
//! Stage 1 draws `wallpaper.color` (changed live on config reload). When the compositor supports
//! `wp_single_pixel_buffer_v1` + `wp_viewporter`, the color is a single pixel stretched by
//! the compositor, so the wallpaper costs no buffer memory at all. Otherwise a full-size
//! shm buffer is filled once.

use jantar_config::Color;
use smithay_client_toolkit::{
    reexports::{
        client::{
            QueueHandle,
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_shm},
        },
        protocols::wp::viewporter::client::wp_viewport::WpViewport,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};

use crate::shell::{Globals, Ignore, Shell};

pub struct Wallpaper {
    pub layer: LayerSurface,
    size: (u32, u32),
    configured: bool,
    color: Color,
    viewport: Option<WpViewport>,
    pixel: Option<WlBuffer>,
    pool: Option<SlotPool>,
}

impl Wallpaper {
    pub fn new(globals: &Globals, qh: &QueueHandle<Shell>, output: &WlOutput, color: Color) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let layer = globals.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Background,
            Some("jantar-wallpaper"),
            Some(output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_size(0, 0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();
        Self {
            layer,
            size: (0, 0),
            configured: false,
            color,
            viewport: None,
            pixel: None,
            pool: None,
        }
    }

    pub fn configure(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, size: (u32, u32)) {
        let changed = !self.configured || size != self.size;
        self.size = size;
        self.configured = true;
        if changed {
            self.draw(globals, qh);
        }
    }

    /// Change the color (config reload); redraws right away when already configured.
    pub fn set_color(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, color: Color) {
        if color == self.color {
            return;
        }
        self.color = color;
        // Attach the new single-pixel buffer first, then release the old one.
        let old = self.pixel.take();
        if self.configured {
            self.draw(globals, qh);
        }
        if let Some(b) = old {
            b.destroy();
        }
    }

    fn draw(&mut self, globals: &Globals, qh: &QueueHandle<Shell>) {
        let color = self.color;
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        let surface = self.layer.wl_surface().clone();
        if let (Some(spb), Some(viewporter)) = (&globals.single_pixel, &globals.viewporter) {
            let viewport = self
                .viewport
                .get_or_insert_with(|| viewporter.get_viewport(&surface, qh, Ignore));
            let buffer = self.pixel.get_or_insert_with(|| {
                // Premultiplied alpha, each channel scaled to the full u32 range.
                let ch = |c: u8| (u32::from(c) * u32::from(color.a) / 255) * 0x0101_0101;
                spb.create_u32_rgba_buffer(
                    ch(color.r),
                    ch(color.g),
                    ch(color.b),
                    u32::from(color.a) * 0x0101_0101,
                    qh,
                    Ignore,
                )
            });
            viewport.set_destination(w as i32, h as i32);
            surface.attach(Some(buffer), 0, 0);
            surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            surface.commit();
            log::debug!("wallpaper {w}x{h}: single-pixel buffer");
            return;
        }
        self.draw_shm(globals);
    }

    fn draw_shm(&mut self, globals: &Globals) {
        let color = self.color;
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let len = (w * h * 4) as usize;
        let pool = match &mut self.pool {
            Some(p) => p,
            None => match SlotPool::new(len, &globals.shm) {
                Ok(p) => self.pool.insert(p),
                Err(e) => {
                    log::error!("wallpaper: cannot create shm pool: {e}");
                    return;
                }
            },
        };
        let Ok((buffer, canvas)) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else {
            log::error!("wallpaper: cannot create shm buffer {w}x{h}");
            return;
        };
        // Argb8888 little-endian = B, G, R, A bytes, premultiplied.
        let pm = |c: u8| (u16::from(c) * u16::from(color.a) / 255) as u8;
        let px = [pm(color.b), pm(color.g), pm(color.r), color.a];
        for chunk in canvas.as_chunks_mut::<4>().0 {
            *chunk = px;
        }
        let surface = self.layer.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            surface.commit();
        }
        log::debug!("wallpaper {w}x{h}: shm buffer");
    }
}

impl Drop for Wallpaper {
    fn drop(&mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(b) = self.pixel.take() {
            b.destroy();
        }
    }
}
