//! Wallpaper thumbnails, made off the UI thread (iced's executor) and kept in memory;
//! see [`crate::thumbcache`] for the shared on-disk cache.

use std::fmt;
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::thumbcache;

/// Thumbnail box in logical pixels (16:9); images keep their aspect ratio inside it.
pub const WIDTH: u32 = 176;
pub const HEIGHT: u32 = 99;

/// Decoded thumbnail pixels (RGBA, straight alpha).
#[derive(Clone)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl fmt::Debug for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Rgba({}x{})", self.width, self.height)
    }
}

/// The thumbnail of `path`: from the shared thumbnail cache when it has a current one,
/// otherwise decoded (with its EXIF orientation) and stored there for next time.
pub fn make(path: &Path) -> Result<Rgba, String> {
    let large = match thumbcache::load(path) {
        Some(img) => img,
        None => {
            let img = decode(path)?;
            let large = if img.width() > thumbcache::LARGE || img.height() > thumbcache::LARGE {
                img.thumbnail(thumbcache::LARGE, thumbcache::LARGE)
            } else {
                img
            };
            // The full image is dropped here; only the cache-size thumbnail stays.
            thumbcache::store(path, &large.to_rgba8());
            large
        }
    };
    let thumb = large.thumbnail(WIDTH, HEIGHT).into_rgba8();
    Ok(Rgba {
        width: thumb.width(),
        height: thumb.height(),
        pixels: thumb.into_raw(),
    })
}

/// Decode an image file, applying its EXIF orientation.
/// Mirrors jantar-shell's `loader::decode`; keep the two in step.
fn decode(path: &Path) -> Result<DynamicImage, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}
