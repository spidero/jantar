//! Putting a tiny-skia pixmap on a surface through wl_shm.

use smithay_client_toolkit::{
    reexports::client::protocol::{wl_shm::Format, wl_surface::WlSurface},
    shm::{Shm, slot::SlotPool},
};
use tiny_skia::Pixmap;

/// Pick the shm format: tiny-skia stores premultiplied RGBA bytes, which is `Abgr8888`
/// on little-endian, so no conversion is needed when the compositor supports it.
pub fn pick_format(shm: &Shm) -> Format {
    if cfg!(target_endian = "little") && shm.formats().contains(&Format::Abgr8888) {
        Format::Abgr8888
    } else {
        Format::Argb8888
    }
}

/// Copy `pixmap` into a new shm buffer from `pool`, attach it to `surface` and commit.
pub fn present(pool: &mut SlotPool, format: Format, surface: &WlSurface, pixmap: &Pixmap, scale: i32) {
    let (w, h) = (pixmap.width() as i32, pixmap.height() as i32);
    let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, format) {
        Ok(b) => b,
        Err(e) => {
            log::error!("cannot create shm buffer {w}x{h}: {e}");
            return;
        }
    };
    let src = pixmap.data();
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
    surface.set_buffer_scale(scale);
    surface.damage_buffer(0, 0, w, h);
    match buffer.attach_to(surface) {
        Ok(()) => surface.commit(),
        Err(e) => log::error!("cannot attach buffer: {e}"),
    }
}
