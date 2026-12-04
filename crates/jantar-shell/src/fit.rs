//! Placing a wallpaper image on an output (`wallpaper.fit`) and producing the output rows.
//!
//! Everything here works in device pixels and is independent of Wayland, so it is tested
//! directly. Rows are produced one at a time in `Xrgb8888` (little-endian B, G, R, X bytes),
//! which lets the loader stream them into shared memory without a full-size temporary.

use fast_image_resize::{PixelType, ResizeOptions, Resizer, images::Image};
use jantar_config::{Color, Fit};

/// Where the image goes: `src` is the part of the image used (x, y, w, h; fractional for
/// scaled modes), `dst` the integer rectangle it covers on the output (x, y, w, h).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub src: (f64, f64, f64, f64),
    pub dst: (u32, u32, u32, u32),
}

/// Placement of an `img`-sized image on an `out`-sized output. `Tile` is handled by
/// [`compose`] and placed like `Center` here. Sizes must be non-zero.
pub fn place(img: (u32, u32), out: (u32, u32), fit: Fit) -> Placement {
    let (iw, ih) = (f64::from(img.0), f64::from(img.1));
    let (ow, oh) = (f64::from(out.0), f64::from(out.1));
    match fit {
        Fit::Fill => {
            // Cover the output; crop the image evenly on the overflowing axis.
            let s = (ow / iw).max(oh / ih);
            let (cw, ch) = ((ow / s).min(iw), (oh / s).min(ih));
            Placement {
                src: ((iw - cw) / 2.0, (ih - ch) / 2.0, cw, ch),
                dst: (0, 0, out.0, out.1),
            }
        }
        Fit::Fit => {
            // Whole image visible, letterboxed on one axis.
            let s = (ow / iw).min(oh / ih);
            let dw = ((iw * s).round() as u32).clamp(1, out.0);
            let dh = ((ih * s).round() as u32).clamp(1, out.1);
            Placement {
                src: (0.0, 0.0, iw, ih),
                dst: ((out.0 - dw) / 2, (out.1 - dh) / 2, dw, dh),
            }
        }
        Fit::Center | Fit::Tile => {
            // 1:1 pixels, centered; a larger image is cropped around its middle.
            let (cw, ch) = (img.0.min(out.0), img.1.min(out.1));
            Placement {
                src: (
                    f64::from((img.0 - cw) / 2),
                    f64::from((img.1 - ch) / 2),
                    f64::from(cw),
                    f64::from(ch),
                ),
                dst: ((out.0 - cw) / 2, (out.1 - ch) / 2, cw, ch),
            }
        }
    }
}

/// An RGB8 image (3 bytes per pixel, rows without padding).
pub struct Rgb<'a> {
    pub width: u32,
    pub height: u32,
    pub data: &'a [u8],
}

/// Produce the `out`-sized wallpaper row by row: `emit` receives each row of
/// `out.0 * 4` bytes, top to bottom. Areas the image does not cover get `bg`.
pub fn compose<E>(
    img: &Rgb,
    out: (u32, u32),
    fit: Fit,
    bg: Color,
    mut emit: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<(), E> {
    let bg_px = [bg.b, bg.g, bg.r, 0xff];
    let mut row = vec![0u8; out.0 as usize * 4];

    if fit == Fit::Tile {
        // Repeat from the top-left corner, 1:1 pixels.
        for y in 0..out.1 {
            let src = row_of(img, y % img.height);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let s = (x % img.width as usize) * 3;
                *px = [src[s + 2], src[s + 1], src[s], 0xff];
            }
            emit(&row)?;
        }
        return Ok(());
    }

    let p = place((img.width, img.height), out, fit);
    let (dx, dy, dw, dh) = p.dst;
    let scaled = needs_resize(&p).then(|| resize(img, &p));
    let (sx, sy) = (p.src.0 as usize, p.src.1 as usize);
    for y in 0..out.1 {
        fill(&mut row, bg_px);
        if (dy..dy + dh).contains(&y) {
            let iy = (y - dy) as usize;
            let (src, from) = match &scaled {
                Some(s) => (&s[iy * dw as usize * 3..(iy + 1) * dw as usize * 3], 0),
                None => (row_of(img, (sy + iy) as u32), sx),
            };
            let target = &mut row[dx as usize * 4..(dx + dw) as usize * 4];
            for (i, px) in target.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let s = (from + i) * 3;
                *px = [src[s + 2], src[s + 1], src[s], 0xff];
            }
        }
        emit(&row)?;
    }
    Ok(())
}

fn row_of<'a>(img: &Rgb<'a>, y: u32) -> &'a [u8] {
    let stride = img.width as usize * 3;
    &img.data[y as usize * stride..(y as usize + 1) * stride]
}

fn fill(row: &mut [u8], px: [u8; 4]) {
    for chunk in row.as_chunks_mut::<4>().0 {
        *chunk = px;
    }
}

/// A 1:1 copy at integer offsets needs no resampling.
fn needs_resize(p: &Placement) -> bool {
    let (x, y, w, h) = p.src;
    !(x.fract() == 0.0 && y.fract() == 0.0 && w == f64::from(p.dst.2) && h == f64::from(p.dst.3))
}

/// Resample the `src` part of the image to the `dst` size (RGB8 rows).
fn resize(img: &Rgb, p: &Placement) -> Vec<u8> {
    let (dw, dh) = (p.dst.2, p.dst.3);
    let mut dst = Image::new(dw, dh, PixelType::U8x3);
    let src = fast_image_resize::images::ImageRef::new(img.width, img.height, img.data, PixelType::U8x3);
    let (x, y, w, h) = p.src;
    let options = ResizeOptions::new().crop(x, y, w, h);
    match src {
        Ok(src) => {
            if let Err(e) = Resizer::new().resize(&src, &mut dst, &options) {
                log::warn!("wallpaper: resize failed: {e}");
            }
        }
        Err(e) => log::warn!("wallpaper: bad image buffer: {e}"),
    }
    dst.into_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(img: (u32, u32), out: (u32, u32), fit: Fit) -> Placement {
        place(img, out, fit)
    }

    #[test]
    fn fill_crops_the_wider_image_sideways() {
        // 4:3 image on a 16:9 output: full width, cropped top and bottom.
        let p = placed((1600, 1200), (1920, 1080), Fit::Fill);
        assert_eq!(p.dst, (0, 0, 1920, 1080));
        assert_eq!(p.src.0, 0.0);
        assert_eq!(p.src.2, 1600.0);
        assert!((p.src.3 - 900.0).abs() < 1e-9);
        assert!((p.src.1 - 150.0).abs() < 1e-9);
    }

    #[test]
    fn fill_same_aspect_uses_the_whole_image() {
        let p = placed((3840, 2160), (1920, 1080), Fit::Fill);
        assert_eq!(p.src, (0.0, 0.0, 3840.0, 2160.0));
        assert_eq!(p.dst, (0, 0, 1920, 1080));
    }

    #[test]
    fn fit_letterboxes() {
        // 16:9 image on a 4:3 output: bands above and below.
        let p = placed((1920, 1080), (1600, 1200), Fit::Fit);
        assert_eq!(p.dst, (0, 150, 1600, 900));
        assert_eq!(p.src, (0.0, 0.0, 1920.0, 1080.0));
    }

    #[test]
    fn center_small_image_is_not_scaled() {
        let p = placed((100, 50), (1920, 1080), Fit::Center);
        assert_eq!(p.dst, (910, 515, 100, 50));
        assert_eq!(p.src, (0.0, 0.0, 100.0, 50.0));
        assert!(!needs_resize(&p));
    }

    #[test]
    fn center_large_image_is_cropped_around_the_middle() {
        let p = placed((3840, 2160), (1920, 1080), Fit::Center);
        assert_eq!(p.dst, (0, 0, 1920, 1080));
        assert_eq!(p.src, (960.0, 540.0, 1920.0, 1080.0));
        assert!(!needs_resize(&p));
    }

    /// A 2x1 image: red, blue.
    const RED_BLUE: [u8; 6] = [255, 0, 0, 0, 0, 255];

    fn rows(img: &Rgb, out: (u32, u32), fit: Fit) -> Vec<Vec<[u8; 4]>> {
        let mut rows = Vec::new();
        compose::<()>(img, out, fit, Color::rgb(0, 255, 0), |r| {
            rows.push(r.as_chunks::<4>().0.to_vec());
            Ok(())
        })
        .ok();
        rows
    }

    #[test]
    fn compose_center_fills_background_and_converts_to_xrgb() {
        let img = Rgb {
            width: 2,
            height: 1,
            data: &RED_BLUE,
        };
        let r = rows(&img, (4, 3), Fit::Center);
        let (g, red, blue) = ([0, 255, 0, 255], [0, 0, 255, 255], [255, 0, 0, 255]);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0], vec![g; 4]);
        assert_eq!(r[1], vec![g, red, blue, g]);
        assert_eq!(r[2], vec![g; 4]);
    }

    #[test]
    fn compose_tile_repeats() {
        let img = Rgb {
            width: 2,
            height: 1,
            data: &RED_BLUE,
        };
        let r = rows(&img, (5, 2), Fit::Tile);
        let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
        assert_eq!(r, vec![vec![red, blue, red, blue, red]; 2]);
    }

    #[test]
    fn compose_fill_scales_to_the_output_size() {
        let data = vec![200u8; 8 * 4 * 3];
        let img = Rgb {
            width: 8,
            height: 4,
            data: &data,
        };
        let r = rows(&img, (4, 2), Fit::Fill);
        assert_eq!(r.len(), 2);
        assert!(r.iter().flatten().all(|px| *px == [200, 200, 200, 255]));
    }
}
