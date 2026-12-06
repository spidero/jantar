//! Putting a tiny-skia pixmap on a surface through wl_shm.

use jantar_ui::Rect;
use smithay_client_toolkit::{
    reexports::{
        client::protocol::{wl_shm::Format, wl_surface::WlSurface},
        protocols::wp::viewporter::client::wp_viewport::WpViewport,
    },
    shm::{Shm, slot::SlotPool},
};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

/// Pick the shm format: tiny-skia stores premultiplied RGBA bytes, which is `Abgr8888`
/// on little-endian, so no conversion is needed when the compositor supports it.
pub fn pick_format(shm: &Shm) -> Format {
    if cfg!(target_endian = "little") && shm.formats().contains(&Format::Abgr8888) {
        Format::Abgr8888
    } else {
        Format::Argb8888
    }
}

/// How the buffer maps to the surface's logical size.
pub enum Target<'a> {
    /// Integer scale: the buffer is `scale` times the logical size.
    BufferScale(i32),
    /// Fractional scale: the compositor scales the buffer to this logical size.
    Viewport(&'a WpViewport, (u32, u32)),
}

/// Set how the next attached buffer maps onto `surface`.
pub fn set_target(surface: &WlSurface, target: Target) {
    match target {
        Target::BufferScale(scale) => surface.set_buffer_scale(scale),
        Target::Viewport(viewport, (lw, lh)) => {
            surface.set_buffer_scale(1);
            viewport.set_destination(lw as i32, lh as i32);
        }
    }
}

/// Copy `pixmap` into a new shm buffer from `pool`, attach it to `surface` and commit.
/// `damage` lists the changed areas in buffer pixels; empty means the whole buffer.
/// Returns false when nothing was committed.
pub fn present(
    pool: &mut SlotPool,
    format: Format,
    surface: &WlSurface,
    pixmap: &Pixmap,
    target: Target,
    damage: &[Rect],
) -> bool {
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, format) {
        Ok(b) => b,
        Err(e) => {
            log::error!("cannot create shm buffer {w}x{h}: {e}");
            return false;
        }
    };
    let src = pixmap.data();
    // Slots are 64-byte aligned, so the canvas may be longer than the image.
    let Some(canvas) = canvas.get_mut(..src.len()) else {
        log::error!("shm buffer {w}x{h} is smaller than the image");
        return false;
    };
    if format == Format::Abgr8888 {
        canvas.copy_from_slice(src);
    } else {
        // Argb8888 little-endian = B, G, R, A.
        for (d, s) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            *d = [s[2], s[1], s[0], s[3]];
        }
    }
    set_target(surface, target);
    if damage.is_empty() {
        surface.damage_buffer(0, 0, w, h);
    }
    for r in damage {
        surface.damage_buffer(r.x as i32, r.y as i32, r.w as i32, r.h as i32);
    }
    match buffer.attach_to(surface) {
        Ok(()) => {
            surface.commit();
            true
        }
        Err(e) => {
            log::error!("cannot attach buffer: {e}");
            false
        }
    }
}

/// An RGBA picture (not premultiplied; a notification's or a tray item's), scaled into
/// a `px` square, aspect kept.
pub fn picture(w: u32, h: u32, rgba: &[u8], px: u32) -> Option<Pixmap> {
    let mut src = Pixmap::new(w, h)?;
    for (d, s) in src.pixels_mut().iter_mut().zip(rgba.as_chunks::<4>().0) {
        *d = tiny_skia::ColorU8::from_rgba(s[0], s[1], s[2], s[3]).premultiply();
    }
    let mut out = Pixmap::new(px, px)?;
    let k = px as f32 / w.max(h) as f32;
    let (dx, dy) = ((px as f32 - w as f32 * k) / 2.0, (px as f32 - h as f32 * k) / 2.0);
    let paint = PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_row(k, 0.0, 0.0, k, dx, dy),
        None,
    );
    Some(out)
}

/// A rounded rectangle's outline (the corner radius is capped at half the shorter side).
pub fn rounded_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Fill a rounded rectangle.
pub fn fill_rounded(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: jantar_config::Color) {
    let Some(path) = rounded_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = true;
    pm.fill_path(
        &path,
        &paint,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
}
