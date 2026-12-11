//! Wallpaper: one background layer surface per output.
//!
//! Without an image (or while it loads, or when it fails) the surface shows `wallpaper.color`.
//! When the compositor supports `wp_single_pixel_buffer_v1` + `wp_viewporter`, the color is a
//! single pixel stretched by the compositor, so it costs no buffer memory at all; otherwise
//! a full-size shm buffer is filled once.
//!
//! Images are prepared by [`crate::loader`] at the exact device size (fractional scale via
//! `wp_viewporter`, else integer `buffer_scale`) and arrive as a memfd, which becomes the
//! surface's `wl_shm` buffer. When the compositor releases that buffer (it keeps its own
//! copy), the buffer and pool are destroyed and the memory is returned; the surface keeps
//! showing the image.

use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};

use jantar_config::{Color, Fit};
use smithay_client_toolkit::{
    compositor::FrameCallbackData,
    dispatch2::Dispatch2,
    reexports::{
        client::{
            Connection, QueueHandle,
            protocol::{
                wl_buffer::{self, WlBuffer},
                wl_output::WlOutput,
                wl_shm::{self, Format},
                wl_shm_pool::WlShmPool,
                wl_subsurface::WlSubsurface,
                wl_surface::WlSurface,
            },
        },
        protocols::wp::{
            alpha_modifier::v1::client::wp_alpha_modifier_surface_v1::WpAlphaModifierSurfaceV1,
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

use crate::loader::{Frame, Key};
use crate::render::{self, Target};
use crate::scale::SurfaceScale;
use crate::shell::{Globals, Ignore, Shell};

/// User data of image buffers: tells the shell when the compositor lets go of one.
pub struct ImageBuffer;

impl Dispatch2<WlBuffer, Shell> for ImageBuffer {
    fn event(
        &self,
        shell: &mut Shell,
        obj: &WlBuffer,
        event: wl_buffer::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let wl_buffer::Event::Release = event {
            shell.wallpaper_buffer_released(obj);
        }
    }
}

/// The image buffer currently attached (until the compositor releases it).
struct Attached {
    pool: WlShmPool,
    buffer: WlBuffer,
}

impl Attached {
    fn destroy(self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

/// The surface above the wallpaper on which the next image fades in (created on the
/// first crossfade, kept for later ones, without a buffer between transitions).
struct Fade {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: Option<WpViewport>,
    alpha: WpAlphaModifierSurfaceV1,
}

impl Fade {
    fn new(globals: &Globals, qh: &QueueHandle<Shell>, parent: &WlSurface) -> Option<Self> {
        let (Some(subcompositor), Some(alpha)) = (&globals.subcompositor, &globals.alpha_modifier) else {
            return None;
        };
        let surface = globals.compositor.create_surface(qh);
        let subsurface = subcompositor.get_subsurface(&surface, parent, qh, Ignore);
        // Right above the wallpaper, below the desktop icons (also subsurfaces).
        subsurface.place_above(parent);
        // Frames are driven by the fade surface alone, without committing the parent.
        subsurface.set_desync();
        // Pointer input goes through to the wallpaper (menus in step 2.4).
        let region = globals.compositor.wl_compositor().create_region(qh, Ignore);
        surface.set_input_region(Some(&region));
        region.destroy();
        let viewport = globals
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(&surface, qh, Ignore));
        let alpha = alpha.get_surface(&surface, qh, Ignore);
        Some(Self {
            surface,
            subsurface,
            viewport,
            alpha,
        })
    }

    fn set_alpha(&self, a: f64) {
        self.alpha
            .set_multiplier((a.clamp(0.0, 1.0) * f64::from(u32::MAX)) as u32);
    }

    fn destroy(self) {
        self.alpha.destroy();
        if let Some(v) = self.viewport {
            v.destroy();
        }
        self.subsurface.destroy();
        self.surface.destroy();
    }
}

/// A crossfade in progress: `next` fades in over the current image.
struct Transition {
    next: Attached,
    key: Key,
    start: Instant,
    duration: Duration,
    frames: u32,
}

/// What the wallpaper surface shows.
#[derive(Debug, Clone, PartialEq)]
enum OnScreen {
    /// Nothing yet (before the first configure).
    Nothing,
    Color(Color),
    /// An image; its buffer may already be released by the compositor.
    Image(Key),
    /// Loading this image failed; the color is shown instead (once drawn).
    Failed(Key, Option<Color>),
}

impl OnScreen {
    /// The image shown or that failed: it is not loaded again.
    fn key(&self) -> Option<&Key> {
        match self {
            Self::Image(k) | Self::Failed(k, _) => Some(k),
            Self::Nothing | Self::Color(_) => None,
        }
    }

    /// The plain color on screen, if that is what shows.
    fn color(&self) -> Option<Color> {
        match self {
            Self::Color(c) | Self::Failed(_, Some(c)) => Some(*c),
            _ => None,
        }
    }

    /// `color` was drawn on the surface.
    fn color_drawn(&mut self, color: Color) {
        match self {
            Self::Failed(_, drawn) => *drawn = Some(color),
            other => *other = Self::Color(color),
        }
    }
}

pub struct Wallpaper {
    pub layer: LayerSurface,
    /// Logical size from the last configure.
    size: (u32, u32),
    configured: bool,
    color: Color,
    scale: SurfaceScale,
    /// The 1x1 color buffer (wp_single_pixel_buffer_v1) and its color.
    pixel: Option<(WlBuffer, Color)>,
    pool: Option<SlotPool>,
    screen: OnScreen,
    /// The job whose result should be shown next.
    pending: Option<(u64, Key)>,
    attached: Option<Attached>,
    /// A decoded image waiting for the other outputs before its crossfade starts.
    ready: Option<(Attached, Key)>,
    transition: Option<Transition>,
    fade: Option<Fade>,
}

impl Wallpaper {
    pub fn new(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        output: &WlOutput,
        color: Color,
        scale: i32,
    ) -> Self {
        let surface = globals.compositor.create_surface(qh);
        let scale = SurfaceScale::new(globals, qh, &surface, scale.max(1) as u32 * 120);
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
            scale,
            pixel: None,
            pool: None,
            screen: OnScreen::Nothing,
            pending: None,
            attached: None,
            ready: None,
            transition: None,
            fade: None,
        }
    }

    /// Apply a configure; returns true when the size changed (a new image size is due).
    pub fn configure(&mut self, globals: &Globals, qh: &QueueHandle<Shell>, size: (u32, u32)) -> bool {
        let changed = !self.configured || size != self.size;
        self.size = size;
        self.configured = true;
        if !changed {
            return false;
        }
        if self.shows_image() {
            // Keep the old image (stretched by the viewport) until the new size is ready.
            if let Some(viewport) = self.scale.viewport() {
                viewport.set_destination(size.0 as i32, size.1 as i32);
                self.layer.wl_surface().commit();
            }
            if let (Some(_), Some(fade)) = (&self.transition, &self.fade)
                && let Some(viewport) = &fade.viewport
            {
                viewport.set_destination(size.0 as i32, size.1 as i32);
                fade.surface.commit();
            }
        } else {
            self.draw_color(globals, qh);
        }
        true
    }

    /// Current scale in 1/120 units.
    pub fn scale120(&self) -> u32 {
        self.scale.get()
    }

    pub fn is_fractional(&self, obj: &WpFractionalScaleV1) -> bool {
        self.scale.is(obj)
    }

    /// Integer scale from wl_surface; ignored when fractional scaling is in use.
    /// Returns true when the device size changed.
    pub fn set_scale(&mut self, scale: i32) -> bool {
        self.scale.set_integer(scale)
    }

    /// Returns true when the device size changed.
    pub fn set_scale120(&mut self, scale120: u32) -> bool {
        self.scale.set(scale120)
    }

    /// The output's size in logical px (as configured).
    pub fn logical_size(&self) -> (u32, u32) {
        self.size
    }

    /// Size of an image buffer in device pixels; None before the first configure.
    fn device_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.size;
        if !self.configured || w == 0 || h == 0 {
            return None;
        }
        Some((self.scale.device(w), self.scale.device(h)))
    }

    /// The image this wallpaper should load, or None for the plain color. Returns None
    /// as well when that image is already shown, failed or being loaded. Going back to the
    /// image on screen drops work for another one (a pending job, a ready image or a
    /// running crossfade), so that late result does not replace it.
    pub fn want(&mut self, image: Option<&Path>, fit: Fit, color: Color, backdrop: bool) -> Option<Key> {
        let key = Key {
            path: image?.to_path_buf(),
            size: self.device_size()?,
            fit,
            color,
            backdrop,
        };
        if self.screen.key() == Some(&key) {
            self.pending = None;
            self.cancel_transition();
            return None;
        }
        let known = self.pending.as_ref().is_some_and(|(_, k)| *k == key)
            || self.ready.as_ref().is_some_and(|(_, k)| *k == key)
            || self.transition.as_ref().is_some_and(|t| t.key == key);
        (!known).then_some(key)
    }

    /// Remember the configured color (fallback while an image loads or when it fails).
    /// What is on screen changes only when the color is drawn.
    pub fn note_color(&mut self, color: Color) {
        self.color = color;
    }

    pub fn pending_job(&self) -> Option<&(u64, Key)> {
        self.pending.as_ref()
    }

    pub fn set_pending(&mut self, id: u64, key: Key) {
        self.pending = Some((id, key));
    }

    /// Show the plain color (set by [`Self::note_color`]) instead of any image.
    pub fn show_color(&mut self, globals: &Globals, qh: &QueueHandle<Shell>) {
        self.pending = None;
        self.cancel_transition();
        // Only the color stays of what is on screen (an image is about to be replaced).
        self.screen = match self.screen.color() {
            Some(c) => OnScreen::Color(c),
            None => OnScreen::Nothing,
        };
        if self.configured && self.screen != OnScreen::Color(self.color) {
            self.draw_color(globals, qh);
        }
        self.drop_image();
    }

    /// The result of job `id` arrived. With `crossfade`, a new picture replacing another
    /// one is kept as ready (see [`Self::start_transition`]); otherwise it is shown at once.
    /// Returns false when the result is no longer wanted.
    pub fn job_done(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        id: u64,
        result: &Result<Frame, String>,
        crossfade: bool,
    ) -> bool {
        let Some((_, key)) = self.pending.take_if(|(p, _)| *p == id) else {
            return false;
        };
        let attached = match result {
            Ok(frame) => make_buffer(globals, qh, frame),
            Err(e) => Err(format!("cannot show {}: {e}", key.path.display())),
        };
        let attached = match attached {
            Ok(a) => a,
            Err(e) => {
                log::warn!("wallpaper: {e}");
                self.finish_transition();
                self.drop_ready();
                self.drop_image();
                self.screen = OnScreen::Failed(key, None);
                if self.configured {
                    self.draw_color(globals, qh);
                }
                return true;
            }
        };
        // Only a different picture over a shown one fades (not a resize, nor the first one).
        let new_picture = matches!(&self.screen, OnScreen::Image(k) if k.path != key.path);
        let can_fade = globals.subcompositor.is_some() && globals.alpha_modifier.is_some();
        if crossfade && can_fade && new_picture {
            if let Some((old, _)) = self.ready.replace((attached, key)) {
                old.destroy();
            }
        } else {
            self.finish_transition();
            self.drop_ready();
            self.show_on_parent(attached, key);
        }
        true
    }

    /// Show a ready image at once (the crossfade was turned off while it waited).
    pub fn show_ready_now(&mut self) {
        if let Some((next, key)) = self.ready.take() {
            self.finish_transition();
            self.show_on_parent(next, key);
        }
    }

    fn drop_ready(&mut self) {
        if let Some((a, _)) = self.ready.take() {
            a.destroy();
        }
    }

    /// Start the crossfade to the ready image, if any. Returns true when one started.
    pub fn start_transition(
        &mut self,
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        duration: Duration,
    ) -> bool {
        let Some((next, key)) = self.ready.take() else {
            return false;
        };
        // A crossfade still running ends now.
        self.finish_transition();
        if self.fade.is_none() {
            self.fade = Fade::new(globals, qh, self.layer.wl_surface());
            // A new subsurface joins the surface tree with the parent's next commit.
            self.layer.wl_surface().commit();
        }
        let Some(fade) = &self.fade else {
            self.show_on_parent(next, key);
            return false;
        };
        let target = match &fade.viewport {
            Some(viewport) => Target::Viewport(viewport, self.size),
            None => Target::BufferScale(self.scale.buffer_scale()),
        };
        render::set_target(&fade.surface, target);
        fade.set_alpha(0.0);
        fade.surface.attach(Some(&next.buffer), 0, 0);
        fade.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        fade.surface.frame(qh, FrameCallbackData(fade.surface.clone()));
        fade.surface.commit();
        self.transition = Some(Transition {
            next,
            key,
            start: Instant::now(),
            duration,
            frames: 0,
        });
        true
    }

    /// A frame callback arrived for `surface`: advance the crossfade if it is ours.
    pub fn on_frame(&mut self, qh: &QueueHandle<Shell>, surface: &WlSurface) -> bool {
        let (Some(t), Some(fade)) = (&mut self.transition, &self.fade) else {
            return false;
        };
        if fade.surface != *surface {
            return false;
        }
        t.frames += 1;
        let p = t.start.elapsed().as_secs_f64() / t.duration.as_secs_f64().max(1e-3);
        if p >= 1.0 {
            self.finish_transition();
        } else {
            // Smoothstep: gentle start and end.
            fade.set_alpha(p * p * (3.0 - 2.0 * p));
            fade.surface.frame(qh, FrameCallbackData(fade.surface.clone()));
            fade.surface.commit();
        }
        true
    }

    pub fn has_ready(&self) -> bool {
        self.ready.is_some()
    }

    /// End a running crossfade: the new image goes to the wallpaper surface and the fade
    /// surface is emptied. Also used when frame callbacks stop (output off).
    pub fn finish_transition(&mut self) {
        let Some(t) = self.transition.take() else {
            return;
        };
        log::debug!(
            "crossfade done: {} frames in {} ms",
            t.frames,
            t.start.elapsed().as_millis()
        );
        self.show_on_parent(t.next, t.key);
        if let Some(fade) = &self.fade {
            fade.surface.attach(None, 0, 0);
            fade.surface.commit();
        }
    }

    /// End the crossfade if it has run its full time (frame callbacks may have stopped).
    pub fn finish_overdue_transition(&mut self) {
        if self
            .transition
            .as_ref()
            .is_some_and(|t| t.start.elapsed() >= t.duration)
        {
            self.finish_transition();
        }
    }

    fn cancel_transition(&mut self) {
        self.drop_ready();
        if let Some(t) = self.transition.take() {
            if let Some(fade) = &self.fade {
                fade.surface.attach(None, 0, 0);
                fade.surface.commit();
            }
            t.next.destroy();
        }
    }

    /// The compositor released `buffer`; when it is ours, free its memory.
    pub fn buffer_released(&mut self, buffer: &WlBuffer) -> bool {
        let Some(a) = self.attached.take_if(|a| a.buffer == *buffer) else {
            return false;
        };
        a.destroy();
        log::debug!("wallpaper buffer released by the compositor, memory freed");
        true
    }

    fn shows_image(&self) -> bool {
        matches!(self.screen, OnScreen::Image(_))
    }

    fn drop_image(&mut self) {
        if let Some(a) = self.attached.take() {
            a.destroy();
        }
    }

    /// Put `attached` on the wallpaper surface and forget the previous image.
    fn show_on_parent(&mut self, attached: Attached, key: Key) {
        let surface = self.layer.wl_surface();
        self.scale.apply(surface, self.size);
        surface.attach(Some(&attached.buffer), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
        log::debug!("wallpaper image attached: {}x{}", key.size.0, key.size.1);
        // The previous image buffer (if the compositor still holds it) is no longer needed.
        if let Some(old) = self.attached.replace(attached) {
            old.destroy();
        }
        // Neither is the color fallback.
        if let Some((b, _)) = self.pixel.take() {
            b.destroy();
        }
        self.pool = None;
        self.screen = OnScreen::Image(key);
    }

    fn draw_color(&mut self, globals: &Globals, qh: &QueueHandle<Shell>) {
        let color = self.color;
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        let surface = self.layer.wl_surface().clone();
        if let (Some(spb), Some(viewport)) = (&globals.single_pixel, self.scale.viewport()) {
            // A new color needs a new 1x1 buffer; the old one goes after the attach.
            let old = self.pixel.take_if(|(_, c)| *c != color);
            let (buffer, _) = self.pixel.get_or_insert_with(|| {
                // Premultiplied alpha, each channel scaled to the full u32 range.
                let ch = |c: u8| (u32::from(c) * u32::from(color.a) / 255) * 0x0101_0101;
                let buffer = spb.create_u32_rgba_buffer(
                    ch(color.r),
                    ch(color.g),
                    ch(color.b),
                    u32::from(color.a) * 0x0101_0101,
                    qh,
                    Ignore,
                );
                (buffer, color)
            });
            // A 1x1 buffer only works with buffer scale 1.
            surface.set_buffer_scale(1);
            viewport.set_destination(w as i32, h as i32);
            surface.attach(Some(buffer), 0, 0);
            surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
            surface.commit();
            if let Some((b, _)) = old {
                b.destroy();
            }
            self.screen.color_drawn(color);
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
        surface.set_buffer_scale(1);
        if let Some(viewport) = self.scale.viewport() {
            viewport.set_destination(w, h);
        }
        surface.damage_buffer(0, 0, w, h);
        if buffer.attach_to(surface).is_ok() {
            surface.commit();
            self.screen.color_drawn(color);
        }
        log::debug!("wallpaper {w}x{h}: shm buffer");
    }
}

impl Drop for Wallpaper {
    fn drop(&mut self) {
        if let Some((b, _)) = self.pixel.take() {
            b.destroy();
        }
        self.drop_image();
        self.cancel_transition();
        if let Some(f) = self.fade.take() {
            f.destroy();
        }
    }
}

/// Wrap a finished frame (memfd) in a wl_shm pool and buffer.
fn make_buffer(globals: &Globals, qh: &QueueHandle<Shell>, frame: &Frame) -> Result<Attached, String> {
    let (w, h) = frame.size;
    let stride = w.checked_mul(4).ok_or("image too large")?;
    let len = i32::try_from(u64::from(stride) * u64::from(h)).map_err(|_| "image too large")?;
    let pool = globals
        .shm
        .wl_shm()
        .create_pool(frame.file.as_fd(), len, qh, Ignore);
    let buffer = pool.create_buffer(
        0,
        w as i32,
        h as i32,
        stride as i32,
        Format::Xrgb8888,
        qh,
        ImageBuffer,
    );
    Ok(Attached { pool, buffer })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str) -> Key {
        Key {
            path: path.into(),
            size: (10, 10),
            fit: Fit::Fill,
            color: Color::rgb(0, 0, 0),
            backdrop: false,
        }
    }

    #[test]
    fn on_screen_tracks_the_drawn_color() {
        let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        let mut s = OnScreen::Nothing;
        assert_eq!((s.key(), s.color()), (None, None));
        s.color_drawn(red);
        assert_eq!(s, OnScreen::Color(red));

        // A failed image keeps its key (not loaded again) and gets the color once drawn.
        let mut s = OnScreen::Failed(key("/a.jpg"), None);
        assert_eq!(s.color(), None);
        s.color_drawn(blue);
        assert_eq!(s.key(), Some(&key("/a.jpg")));
        assert_eq!(s.color(), Some(blue));

        // Drawing the color over an image replaces it.
        let mut s = OnScreen::Image(key("/b.jpg"));
        assert_eq!(s.color(), None);
        s.color_drawn(red);
        assert_eq!(s, OnScreen::Color(red));
    }
}
