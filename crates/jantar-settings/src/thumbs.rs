//! Wallpaper thumbnails, decoded off the UI thread (iced's executor) and kept in memory.

use std::fmt;
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageReader};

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

/// Decode `path` (with its EXIF orientation) and shrink it into the thumbnail box.
/// Decoding mirrors jantar-shell's `loader::decode`; keep the two in step.
pub fn make(path: &Path) -> Result<Rgba, String> {
    let reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    // The full image is dropped here; only the thumbnail stays.
    let thumb = img.thumbnail(WIDTH, HEIGHT).into_rgba8();
    Ok(Rgba {
        width: thumb.width(),
        height: thumb.height(),
        pixels: thumb.into_raw(),
    })
}
