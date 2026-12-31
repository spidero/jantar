//! Putting a tiny-skia pixmap on a surface through wl_shm.

use std::path::Path;
use std::sync::LazyLock;

use jantar_config::Color;
use jantar_ui::Rect;
use jantar_xdg::icons::Icons;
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
    if cfg!(target_endian = "little") && !on_pixman() && shm.formats().contains(&Format::Abgr8888) {
        Format::Abgr8888
    } else {
        Format::Argb8888
    }
}

/// Whether the compositor draws on the processor (jantar-session sets this where there is no
/// hardware GL). Pixman blends quickly only pictures in the screen's own order of colors,
/// Argb8888: a moving picture as large as the monitor then takes an eighth of the time.
fn on_pixman() -> bool {
    static PIXMAN: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("WLR_RENDERER").is_some_and(|r| r == "pixman"));
    *PIXMAN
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

/// The icon file at `path`; a one-color icon in color `ink`, that of the text beside it, for
/// the background `paper` (see `jantar_xdg::icons::render_on`).
pub fn icon_on(path: &Path, px: u32, ink: Color, paper: Color) -> Option<Pixmap> {
    let rgb = |c: Color| [c.r, c.g, c.b];
    jantar_xdg::icons::render_on(path, px, rgb(ink), rgb(paper))
}

/// Icon `name` of a plugin, a one-color one in color `ink` for the background `paper`.
pub fn plugin_icon(icons: &mut Icons, name: &str, px: u32, ink: Color, paper: Color) -> Option<Pixmap> {
    let rgb = |c: Color| [c.r, c.g, c.b];
    icons.plugin_icon(name, px, 1, rgb(ink), rgb(paper))
}

/// RGBA pixels (not premultiplied) as a pixmap of the same size.
pub fn rgba_pixmap(w: u32, h: u32, rgba: &[u8]) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h)?;
    for (d, s) in out.pixels_mut().iter_mut().zip(rgba.as_chunks::<4>().0) {
        *d = tiny_skia::ColorU8::from_rgba(s[0], s[1], s[2], s[3]).premultiply();
    }
    Some(out)
}

/// An RGBA picture (not premultiplied; a notification's or a tray item's), scaled into
/// a `px` square, aspect kept.
pub fn picture(w: u32, h: u32, rgba: &[u8], px: u32) -> Option<Pixmap> {
    let src = rgba_pixmap(w, h, rgba)?;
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

/// Blur premultiplied RGBA pixels in place: three box passes each way (close to a
/// gaussian), `r` px wide, edges repeated.
pub fn box_blur(data: &mut [u8], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 || data.len() < w * h * 4 {
        return;
    }
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..h {
            blur_line(data, y * w * 4, 4, w, r, &mut line);
        }
        for x in 0..w {
            blur_line(data, x * 4, w * 4, h, r, &mut line);
        }
    }
}

/// One box pass over `n` pixels starting at byte `start`, `step` bytes apart.
fn blur_line(data: &mut [u8], start: usize, step: usize, n: usize, r: usize, line: &mut Vec<[u8; 4]>) {
    line.clear();
    line.extend((0..n).map(|i| {
        let o = start + i * step;
        [data[o], data[o + 1], data[o + 2], data[o + 3]]
    }));
    let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
    let width = (2 * r + 1) as u32;
    let mut sum = [0u32; 4];
    for i in -(r as isize)..=(r as isize) {
        let p = at(i);
        for c in 0..4 {
            sum[c] += u32::from(p[c]);
        }
    }
    for i in 0..n {
        let o = start + i * step;
        for c in 0..4 {
            data[o + c] = ((sum[c] + width / 2) / width) as u8;
        }
        let (add, sub) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
        for c in 0..4 {
            sum[c] = sum[c] + u32::from(add[c]) - u32::from(sub[c]);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::box_blur;

    #[test]
    fn blur_spreads_and_keeps_flat_areas() {
        // A white pixel in the middle of black: it spreads, the total stays about the same.
        let (w, h) = (9, 9);
        let mut px = vec![0u8; w * h * 4];
        let mid = (4 * w + 4) * 4;
        px[mid..mid + 4].copy_from_slice(&[255, 255, 255, 255]);
        let mut flat = vec![120u8; w * h * 4];
        box_blur(&mut px, w, h, 1);
        box_blur(&mut flat, w, h, 2);
        assert!(px[mid] < 255 && px[mid] > 0);
        assert!(px[(4 * w + 6) * 4] > 0);
        assert!(flat.iter().all(|&v| v == 120));
    }
}
