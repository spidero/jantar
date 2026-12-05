//! Thumbnails shared with other programs, after the freedesktop Thumbnail Managing
//! Standard: `$XDG_CACHE_HOME/thumbnails/large/<md5 of the file URI>.png` (at most
//! 256 px), valid while its `Thumb::MTime` matches the file. File managers write the same
//! files, so the gallery is often ready before jantar-settings has ever seen a folder.
//!
//! MD5 and CRC32 are implemented here (a few dozen lines) rather than adding crates.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbaImage};

/// Size limit of the "large" thumbnails.
pub const LARGE: u32 = 256;

/// The cached thumbnail of `path`, if there is a current one.
pub fn load(path: &Path) -> Option<DynamicImage> {
    let entry = Entry::of(path)?;
    let bytes = std::fs::read(&entry.file).ok()?;
    let text = text_chunks(&bytes);
    let field = |key: &str| text.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if field("Thumb::URI") != Some(entry.uri.as_str())
        || field("Thumb::MTime") != Some(&entry.mtime.to_string())
    {
        return None;
    }
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()
}

/// Save `thumb` (at most [`LARGE`] px) as the thumbnail of `path`. Failures only cost
/// the next decode, so they are logged and otherwise ignored.
pub fn store(path: &Path, thumb: &RgbaImage) {
    let Some(entry) = Entry::of(path) else { return };
    if let Err(e) = entry.write(thumb) {
        eprintln!("jantar-settings: thumbnail cache {}: {e}", entry.file.display());
    }
}

struct Entry {
    file: PathBuf,
    uri: String,
    mtime: u64,
}

impl Entry {
    fn of(path: &Path) -> Option<Self> {
        let dir = cache_dir()?;
        // Thumbnails of thumbnails are not made (the standard says so).
        if !path.is_absolute() || path.starts_with(dir.parent()?) {
            return None;
        }
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs();
        let uri = file_uri(path);
        let name: String = md5(uri.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        Some(Self {
            file: dir.join(format!("{name}.png")),
            uri,
            mtime,
        })
    }

    fn write(&self, thumb: &RgbaImage) -> std::io::Result<()> {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                thumb.as_raw(),
                thumb.width(),
                thumb.height(),
                ExtendedColorType::Rgba8,
            )
            .map_err(std::io::Error::other)?;
        let mtime = self.mtime.to_string();
        let png = with_text(
            png,
            &[
                ("Thumb::URI", self.uri.as_str()),
                ("Thumb::MTime", mtime.as_str()),
                ("Software", "jantar-settings"),
            ],
        )
        .ok_or_else(|| std::io::Error::other("unexpected PNG layout"))?;

        let dir = self
            .file
            .parent()
            .ok_or_else(|| std::io::Error::other("no directory"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // Readers never see a half-written file: write aside, then rename.
        // Unique per write: the gallery makes several thumbnails at once.
        let name = self
            .file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp = dir.join(format!(".{name}.jantar-{}.tmp", std::process::id()));
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(&png))
            .and_then(|()| std::fs::rename(&tmp, &self.file));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn cache_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?).join(".cache"),
    };
    Some(base.join("thumbnails").join("large"))
}

/// `file://` URI of an absolute path, escaped like GLib's `g_filename_to_uri` (which
/// decides the file name other programs use).
fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    const SAFE: &[u8] = b"/!$&'()*+,=:@~-._";
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || SAFE.contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// Keyword/text pairs of the PNG's `tEXt` chunks.
fn text_chunks(png: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = png.get(8..).unwrap_or_default();
    while rest.len() >= 12 {
        let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        let Some(body) = rest.get(8..8 + len) else { break };
        let kind = &rest[4..8];
        if kind == b"IEND" {
            break;
        }
        if kind == b"tEXt"
            && let Some(nul) = body.iter().position(|&b| b == 0)
        {
            // Latin-1: each byte is the code point.
            let latin1 = |b: &[u8]| b.iter().map(|&c| char::from(c)).collect::<String>();
            out.push((latin1(&body[..nul]), latin1(&body[nul + 1..])));
        }
        rest = rest.get(12 + len..).unwrap_or_default();
    }
    out
}

/// Insert `tEXt` chunks right after IHDR (which is always first, 25 bytes long).
fn with_text(mut png: Vec<u8>, entries: &[(&str, &str)]) -> Option<Vec<u8>> {
    const AFTER_IHDR: usize = 8 + 25;
    if png.get(12..16) != Some(b"IHDR") || png.len() < AFTER_IHDR {
        return None;
    }
    let mut chunks = Vec::new();
    for (key, value) in entries {
        let mut data = b"tEXt".to_vec();
        data.extend_from_slice(key.as_bytes());
        data.push(0);
        // URIs are ASCII after escaping; other values here are ASCII too.
        data.extend_from_slice(value.as_bytes());
        chunks.extend_from_slice(&((data.len() - 4) as u32).to_be_bytes());
        chunks.extend_from_slice(&data);
        chunks.extend_from_slice(&crc32(&data).to_be_bytes());
    }
    png.splice(AFTER_IHDR..AFTER_IHDR, chunks);
    Some(png)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// MD5 (RFC 1321). Used only for file names, as the standard requires.
fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15,
        21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: [u32; 64] = std::array::from_fn(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());

    let mut h: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in msg.as_chunks::<64>().0 {
        let m: [u32; 16] = std::array::from_fn(|i| {
            u32::from_le_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]])
        });
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 16];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn md5_test_suite() {
        // RFC 1321, appendix A.5.
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&md5(b"message digest")), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            hex(&md5(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            )),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn crc32_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn uris_and_names_match_gnome() {
        // A thumbnail written by GNOME's ThumbnailFactory (file name = md5 of the URI).
        let uri = file_uri(Path::new("/run/media/spider/MAXTOR/Na Compo/wojak.bmp"));
        assert_eq!(uri, "file:///run/media/spider/MAXTOR/Na%20Compo/wojak.bmp");
        assert_eq!(hex(&md5(uri.as_bytes())), "2c162680e7400c000188e75b1c19f79b");
        assert_eq!(
            file_uri(Path::new("/home/u/Narzędzia/a(1)+b.png")),
            "file:///home/u/Narz%C4%99dzia/a(1)+b.png"
        );
        assert_eq!(file_uri(Path::new("/a;b.png")), "file:///a%3Bb.png");
    }

    #[test]
    fn text_chunks_round_trip_and_the_png_still_decodes() {
        let img = RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(img.as_raw(), 3, 2, ExtendedColorType::Rgba8)
            .expect("encode");
        let png = with_text(png, &[("Thumb::URI", "file:///a.png"), ("Thumb::MTime", "42")]).expect("layout");
        assert_eq!(
            text_chunks(&png),
            vec![
                ("Thumb::URI".to_string(), "file:///a.png".to_string()),
                ("Thumb::MTime".to_string(), "42".to_string())
            ]
        );
        let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode");
        assert_eq!(back.to_rgba8(), img);
    }
}
