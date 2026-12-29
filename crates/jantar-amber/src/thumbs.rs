//! Small pictures of files for the icon view. One thread makes them, only for what is on
//! the screen now; those made are kept up to [`LIMIT`] bytes. They are shared with other
//! programs through `~/.cache/thumbnails` (the freedesktop Thumbnail Managing Standard),
//! where also pictures of films or documents made by others are found.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use md5::{Digest, Md5};
use tiny_skia::Pixmap;

/// Memory for the pictures kept; those on the screen are kept whatever they take.
const LIMIT: usize = 32 << 20;
/// Files larger than this get no picture made (one made by others is still shown).
const MAX_FILE: u64 = 100 << 20;
/// A drawing (SVG) larger than this is not rendered.
const MAX_SVG: u64 = 4 << 20;
/// Memory for decoding one picture.
const MAX_ALLOC: u64 = 256 << 20;

/// A file as it was when its picture was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub path: PathBuf,
    pub mtime: i64,
    /// The side of the square the picture fits, in pixels.
    pub px: u32,
}

/// What the thread made: `None` when the file has no picture.
#[derive(Debug)]
pub struct Done {
    key: Key,
    picture: Option<Pixmap>,
}

#[derive(Default)]
struct Queue {
    todo: VecDeque<Key>,
    /// Being made now.
    now: Option<Key>,
    quit: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

struct Kept {
    picture: Option<Pixmap>,
    /// The drawing that needed it last.
    used: u64,
}

pub struct Thumbs {
    kept: HashMap<Key, Kept>,
    bytes: usize,
    round: u64,
    shared: Shared,
    /// Taken by the thread, started with the first picture wanted.
    send: Option<Box<dyn Fn(Done) + Send>>,
}

/// A thread that panicked while holding the queue leaves it usable.
fn lock(m: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Thumbs {
    /// `send` gets each picture made, in the thread making them.
    pub fn new(send: impl Fn(Done) + Send + 'static) -> Self {
        Self {
            kept: HashMap::new(),
            bytes: 0,
            round: 0,
            shared: Shared::default(),
            send: Some(Box::new(send)),
        }
    }

    /// The files on the screen now, in order: those without a picture yet are asked for,
    /// those asked for before and gone from the screen are not made any more.
    pub fn want(&mut self, shown: Vec<Key>) {
        self.round += 1;
        let mut missing = VecDeque::new();
        for key in shown {
            match self.kept.get_mut(&key) {
                Some(k) => k.used = self.round,
                None => missing.push_back(key),
            }
        }
        if missing.is_empty() && self.send.is_some() {
            return;
        }
        if let Some(send) = self.send.take() {
            let shared = self.shared.clone();
            std::thread::spawn(move || work(&shared, &send));
        }
        let mut q = lock(&self.shared.0);
        missing.retain(|k| q.now.as_ref() != Some(k));
        q.todo = missing;
        drop(q);
        self.shared.1.notify_one();
    }

    pub fn get(&self, key: &Key) -> Option<&Pixmap> {
        self.kept.get(key)?.picture.as_ref()
    }

    /// Keep what the thread made, and let go of the pictures not seen for the longest.
    pub fn done(&mut self, done: Done) {
        let size = |p: &Option<Pixmap>| p.as_ref().map_or(0, |p| p.data().len());
        self.bytes += size(&done.picture);
        let kept = Kept {
            picture: done.picture,
            used: self.round,
        };
        if let Some(old) = self.kept.insert(done.key, kept) {
            self.bytes -= size(&old.picture);
        }
        while self.bytes > LIMIT {
            let oldest = self
                .kept
                .iter()
                .filter(|(_, k)| k.used < self.round && k.picture.is_some())
                .min_by_key(|(_, k)| k.used)
                .map(|(key, _)| key.clone());
            let Some(k) = oldest.and_then(|key| self.kept.remove(&key)) else {
                break;
            };
            self.bytes -= size(&k.picture);
        }
        // Files without a picture take little, but not nothing.
        if self.kept.len() > 20_000 {
            let round = self.round;
            self.kept.retain(|_, k| k.used == round || k.picture.is_some());
        }
    }

    /// No icon view any more: the pictures go.
    pub fn clear(&mut self) {
        if !self.kept.is_empty() {
            self.kept = HashMap::new();
            self.bytes = 0;
        }
        lock(&self.shared.0).todo.clear();
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        lock(&self.shared.0).quit = true;
        self.shared.1.notify_one();
    }
}

fn work(shared: &Shared, send: &dyn Fn(Done)) {
    let cache = jantar_xdg::dirs::cache_home().map(|d| d.join("thumbnails"));
    let trash = jantar_xdg::trash::files_dir();
    loop {
        let key = {
            let mut q = lock(&shared.0);
            loop {
                if q.quit {
                    return;
                }
                if let Some(key) = q.todo.pop_front() {
                    q.now = Some(key.clone());
                    break key;
                }
                q = shared
                    .1
                    .wait(q)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        // What is in the Trash leaves no trace elsewhere, and a thumbnail gets none.
        let store = [&cache, &trash]
            .into_iter()
            .flatten()
            .all(|d| !key.path.starts_with(d));
        let picture = make(&key, cache.as_deref(), store);
        lock(&shared.0).now = None;
        send(Done { key, picture });
    }
}

/// The picture of a file: a drawing rendered, one from the cache, or made (and kept there
/// when `store`).
fn make(key: &Key, cache: Option<&Path>, store: bool) -> Option<Pixmap> {
    let meta = key.path.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let ext = crate::panel::ext(key.path.file_name()?.to_str()?).to_lowercase();
    if ext == "svg" {
        return (meta.len() <= MAX_SVG)
            .then(|| jantar_xdg::icons::render(&key.path, key.px))
            .flatten();
    }
    let uri = uri(&key.path);
    let name = format!("{}.png", hex(&Md5::digest(uri.as_bytes())));
    // The smallest kind that is not smaller than asked for.
    let (kind, side) = [("normal", 128), ("large", 256), ("x-large", 512)]
        .into_iter()
        .find(|(_, side)| *side >= key.px)
        .unwrap_or(("xx-large", 1024));
    let file = cache.map(|c| c.join(kind).join(&name));
    if let Some(img) = file.as_deref().and_then(|f| cached(f, key.mtime)) {
        return fitted(img, key.px);
    }
    if !crate::viewer::is_picture(&key.path) || meta.len() > MAX_FILE {
        return None;
    }
    let img = match crate::viewer::open_picture(&key.path, Some(MAX_ALLOC)) {
        Ok(img) => img,
        Err(e) => {
            log::debug!("no thumbnail of {}: {e}", key.path.display());
            return None;
        }
    };
    let small = if img.width() > side || img.height() > side {
        img.thumbnail(side, side)
    } else {
        img
    };
    if store
        && let Some(file) = &file
        && let Err(e) = keep(file, &small.to_rgba8(), &uri, key.mtime)
    {
        log::debug!("{}: {e}", file.display());
    }
    fitted(small, key.px)
}

/// The file's URI as other programs (GLib) write it: thumbnails are named after it.
fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"!$&'()*+,-./:=@_~".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri += &format!("%{b:02X}");
        }
    }
    uri
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `img` made to fit a `px` square (never larger than it is).
fn fitted(img: image::DynamicImage, px: u32) -> Option<Pixmap> {
    let img = if img.width() > px || img.height() > px {
        img.resize(px, px, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    crate::viewer::to_pixmap(img).ok()
}

/// The thumbnail `file`, when it is of the file as it was at `mtime`.
fn cached(file: &Path, mtime: i64) -> Option<image::DynamicImage> {
    let input = BufReader::new(std::fs::File::open(file).ok()?);
    let limits = png::Limits { bytes: 16 << 20 };
    let mut decoder = png::Decoder::new_with_limits(input, limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let made_of = reader
        .info()
        .uncompressed_latin1_text
        .iter()
        .find(|t| t.keyword == "Thumb::MTime")
        .and_then(|t| t.text.split('.').next()?.trim().parse::<i64>().ok());
    if made_of != Some(mtime) {
        return None;
    }
    let mut data = vec![0; reader.output_buffer_size().filter(|n| *n <= 16 << 20)?];
    let frame = reader.next_frame(&mut data).ok()?;
    data.truncate(frame.buffer_size());
    let (w, h) = (frame.width, frame.height);
    use image::DynamicImage as D;
    match frame.color_type {
        png::ColorType::Rgba => image::RgbaImage::from_raw(w, h, data).map(D::ImageRgba8),
        png::ColorType::Rgb => image::RgbImage::from_raw(w, h, data).map(D::ImageRgb8),
        png::ColorType::Grayscale => image::GrayImage::from_raw(w, h, data).map(D::ImageLuma8),
        png::ColorType::GrayscaleAlpha => image::GrayAlphaImage::from_raw(w, h, data).map(D::ImageLumaA8),
        png::ColorType::Indexed => None,
    }
}

/// Write the thumbnail `file` (for this user only), whole or not at all.
fn keep(file: &Path, img: &image::RgbaImage, uri: &str, mtime: i64) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = file.parent().ok_or(io::ErrorKind::NotFound)?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let part = file.with_extension(format!("amber-{}", std::process::id()));
    let _ = std::fs::remove_file(&part);
    let out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?;
    let written = (|| -> Result<(), png::EncodingError> {
        let mut enc = png::Encoder::new(BufWriter::new(out), img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.add_text_chunk("Thumb::URI".into(), uri.into())?;
        enc.add_text_chunk("Thumb::MTime".into(), mtime.to_string())?;
        enc.add_text_chunk("Software".into(), "jantar-amber".into())?;
        let mut w = enc.write_header()?;
        w.write_image_data(img.as_raw())?;
        w.finish()
    })();
    let done = written
        .map_err(io::Error::other)
        .and_then(|()| std::fs::rename(&part, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amber-thumbs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn mtime(p: &Path) -> i64 {
        use std::os::unix::fs::MetadataExt;
        p.metadata().expect("meta").mtime()
    }

    #[test]
    fn made_kept_and_found_again() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("make");
        let file = d.join("a picture.png");
        image::RgbaImage::from_pixel(400, 200, image::Rgba([200, 10, 10, 255]))
            .save(&file)
            .expect("png");
        let cache = d.join("cache");
        let key = Key {
            path: file.clone(),
            mtime: mtime(&file),
            px: 96,
        };
        let p = make(&key, Some(&cache), true).expect("picture");
        assert_eq!((p.width(), p.height()), (96, 48));
        let uri = uri(&file);
        assert!(uri.ends_with("/a%20picture.png"), "{uri}");
        let kept = cache
            .join("normal")
            .join(format!("{}.png", hex(&Md5::digest(uri.as_bytes()))));
        let mode = kept.metadata().expect("kept").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(cached(&kept, key.mtime).map(|i| i.width()), Some(128));
        assert!(cached(&kept, key.mtime + 1).is_none(), "of an older file");
        // Found in the cache, though the file can no longer be decoded.
        std::fs::write(&file, "x").expect("write");
        let p = make(&key, Some(&cache), true).expect("from the cache");
        assert_eq!(p.width(), 96);
        // Not kept when it must not be; the larger kind for a larger size.
        let big = d.join("b.png");
        image::RgbaImage::new(300, 300).save(&big).expect("png");
        let key = Key {
            mtime: mtime(&big),
            path: big,
            px: 200,
        };
        assert!(make(&key, Some(&cache), false).is_some());
        assert!(!cache.join("large").exists());
        assert!(make(&key, Some(&cache), true).is_some());
        assert!(cache.join("large").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_oldest_go_first_and_the_shown_stay() {
        let mut t = Thumbs::new(|_| {});
        let key = |i: i64| Key {
            path: format!("/x/{i}").into(),
            mtime: i,
            px: 1024,
        };
        // 4 MiB each: eight fit.
        let picture = || Pixmap::new(1024, 1024);
        for i in 0..8 {
            t.round += 1;
            t.done(Done {
                key: key(i),
                picture: picture(),
            });
        }
        assert_eq!(t.kept.len(), 8);
        t.round += 1;
        t.kept.get_mut(&key(0)).expect("kept").used = t.round;
        t.done(Done {
            key: key(8),
            picture: picture(),
        });
        assert!(t.get(&key(0)).is_some() && t.get(&key(1)).is_none());
        assert_eq!(t.bytes, LIMIT);
        // All on the screen: nothing goes, though it is over the limit.
        for k in t.kept.values_mut() {
            k.used = t.round;
        }
        t.done(Done {
            key: key(9),
            picture: picture(),
        });
        assert_eq!(t.kept.len(), 9);
        t.clear();
        assert_eq!(t.bytes, 0);
    }
}
