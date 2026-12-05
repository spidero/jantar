//! Scale of one surface, shared by the wallpaper, the panel and the menu.
//!
//! With wp_fractional_scale_v1 (and wp_viewporter) the compositor sends the preferred
//! scale in 1/120 units; buffers are drawn at the exact device size and the viewport maps
//! them to the logical size. Without it, the integer scale of wl_surface is used with
//! `buffer_scale`. A viewport alone (no fractional scale) still maps buffers, which the
//! wallpaper needs for its 1x1 color buffer and for stretching an old image.

use smithay_client_toolkit::reexports::{
    client::{QueueHandle, protocol::wl_surface::WlSurface},
    protocols::wp::{
        fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
        viewporter::client::wp_viewport::WpViewport,
    },
};

use crate::render::{self, Target};
use crate::shell::{FractionalScale, Globals, Ignore, Shell};

pub struct SurfaceScale {
    /// Scale in 1/120 units, e.g. 180 = 1.5.
    scale120: u32,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
}

impl SurfaceScale {
    /// Ask for the preferred scale of `surface`, starting at `scale120`.
    pub fn new(globals: &Globals, qh: &QueueHandle<Shell>, surface: &WlSurface, scale120: u32) -> Self {
        let viewport = globals
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(surface, qh, Ignore));
        let fractional = match (&globals.fractional_scale, &viewport) {
            (Some(manager), Some(_)) => Some(manager.get_fractional_scale(surface, qh, FractionalScale)),
            _ => None,
        };
        Self {
            scale120: scale120.max(1),
            fractional,
            viewport,
        }
    }

    /// Current scale in 1/120 units.
    pub fn get(&self) -> u32 {
        self.scale120
    }

    pub fn factor(&self) -> f32 {
        self.scale120 as f32 / 120.0
    }

    pub fn is_fractional(&self) -> bool {
        self.fractional.is_some()
    }

    /// Whether `obj` is this surface's fractional scale object.
    pub fn is(&self, obj: &WpFractionalScaleV1) -> bool {
        self.fractional.as_ref().is_some_and(|f| f == obj)
    }

    /// A preferred scale from wp_fractional_scale_v1; true when it changed.
    pub fn set(&mut self, scale120: u32) -> bool {
        let scale120 = scale120.max(1);
        let changed = scale120 != self.scale120;
        self.scale120 = scale120;
        changed
    }

    /// The integer scale of wl_surface; ignored when fractional scaling is in use.
    /// True when the scale changed.
    pub fn set_integer(&mut self, scale: i32) -> bool {
        self.fractional.is_none() && self.set(scale.max(1) as u32 * 120)
    }

    /// Logical pixels -> device pixels (at least 1 for a non-zero length).
    pub fn device(&self, v: u32) -> u32 {
        device(v, self.scale120, self.fractional.is_some())
    }

    /// [`Self::device`] as a closure that does not borrow `self`.
    pub fn to_device(&self) -> impl Fn(u32) -> u32 + Copy + use<> {
        let (scale120, fractional) = (self.scale120, self.fractional.is_some());
        move |v| device(v, scale120, fractional)
    }

    /// The integer buffer scale used without a viewport.
    pub fn buffer_scale(&self) -> i32 {
        (self.scale120 / 120).max(1) as i32
    }

    pub fn viewport(&self) -> Option<&WpViewport> {
        self.viewport.as_ref()
    }

    /// How a device-size buffer maps onto `logical` size on this surface.
    pub fn target(&self, logical: (u32, u32)) -> Target<'_> {
        match &self.viewport {
            Some(viewport) => Target::Viewport(viewport, logical),
            None => Target::BufferScale(self.buffer_scale()),
        }
    }

    /// Set the buffer scale or viewport destination of `surface` for the next attach.
    pub fn apply(&self, surface: &WlSurface, logical: (u32, u32)) {
        render::set_target(surface, self.target(logical));
    }
}

impl Drop for SurfaceScale {
    fn drop(&mut self) {
        if let Some(f) = self.fractional.take() {
            f.destroy();
        }
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
    }
}

fn device(v: u32, scale120: u32, fractional: bool) -> u32 {
    if v == 0 {
        0
    } else if fractional {
        ((f64::from(v) * f64::from(scale120) / 120.0).round() as u32).max(1)
    } else {
        v * (scale120 / 120).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::device;

    #[test]
    fn device_pixels() {
        assert_eq!(device(100, 180, true), 150);
        assert_eq!(device(101, 180, true), 152); // 151.5 rounds up
        assert_eq!(device(100, 240, false), 200);
        // Without fractional scaling only the integer part counts.
        assert_eq!(device(100, 180, false), 100);
        assert_eq!(device(1, 1, true), 1);
        assert_eq!(device(0, 180, true), 0);
    }
}
