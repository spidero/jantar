//! Screenshots. Print takes the whole screen with grim. Shift+Print freezes every monitor
//! and opens an editor on it, like Flameshot's: drag an area (a click takes a monitor), drag
//! its handles to change it, mark it up (arrows, boxes, text, pixelate and blur to redact),
//! then copy (Ctrl+C), save (Ctrl+S) or both (Enter). The picture goes to
//! `$XDG_PICTURES_DIR/<Screenshots>/` and, with wl-copy, to the clipboard. A window alone
//! cannot be taken: labwc offers no capture of single windows.
//!
//! The geometry (`geom`) and the drawing (`paint`) know nothing of Wayland. Everything is in
//! the layout's logical coordinates; each monitor's frozen picture keeps its own scale, so
//! monitors of different scales are both sharp, and a saved area across them keeps the
//! highest one.

mod geom;
mod paint;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jantar_config::{Color, Theme};
use jantar_ui::{Rect as UiRect, Style, Text};
use smithay_client_toolkit::{
    reexports::{
        calloop::channel::Sender,
        client::{
            QueueHandle,
            protocol::{wl_output::WlOutput, wl_shm::Format, wl_surface::WlSurface},
        },
        protocols::wp::{
            cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape,
            fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
        },
    },
    seat::keyboard::{KeyEvent, Keysym, Modifiers},
    seat::pointer::{PointerEvent, PointerEventKind},
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerSurface},
    },
    shm::slot::SlotPool,
};
use tiny_skia::{BlendMode, FilterQuality, Paint, Pixmap, PixmapPaint, Stroke, Transform};

use crate::render;
use crate::scale::SurfaceScale;
use crate::shell::{Globals, Shell};
use geom::Handle;
pub use geom::Rect;
use paint::{Icon, Shape as Mark, Tool, View};

/// A drag shorter than this (logical px) is a click: the monitor under it.
const CLICK: f64 = 4.0;
/// How near a handle a press still takes it (logical px).
const GRAB: f64 = 7.0;
/// A selection edge this near a monitor edge snaps to it (logical px).
const SNAP: i32 = 8;
/// The overlay is drawn at most this often while the pointer moves.
pub const FRAME: Duration = Duration::from_millis(16);
/// The preview in the notification (px, the longer side).
const THUMB: u32 = 96;
/// Toolbar button size and the gap between buttons / from the selection (logical px).
const BTN: i32 = 32;
const BTN_GAP: i32 = 4;
const BAR_GAP: i32 = 8;
/// The darkness outside the selection (0-255).
const DIM: u8 = 130;
/// How long the thickness stays shown after the wheel.
const TOAST: Duration = Duration::from_millis(1200);
/// Colors to pick from (the first is the default).
const PALETTE: [Color; 8] = [
    Color::rgb(0xe0, 0x1b, 0x24),
    Color::rgb(0xff, 0x78, 0x00),
    Color::rgb(0xf6, 0xd3, 0x2d),
    Color::rgb(0x33, 0xd1, 0x7a),
    Color::rgb(0x35, 0x84, 0xe4),
    Color::rgb(0x91, 0x41, 0xac),
    Color::rgb(0x00, 0x00, 0x00),
    Color::rgb(0xff, 0xff, 0xff),
];
const SWATCH: i32 = 24;

// ---------------------------------------------------------------------------------------
// Print: the whole screen, by grim.

/// A screenshot taken: where it is (not when only copied), whether it is on the
/// clipboard, a preview (RGBA).
#[derive(Debug)]
pub struct Shot {
    pub path: Option<PathBuf>,
    pub copied: bool,
    pub thumb: Option<(u32, u32, Vec<u8>)>,
}

/// Where the next screenshot goes: `<dir>/Screenshot_<date>_<time>.png` (a number is
/// added when that name is taken). The file is created empty here, so two screenshots
/// in the same second never get the same name.
fn reserve(dir: &Path, now: chrono::NaiveDateTime) -> std::io::Result<PathBuf> {
    let stem = format!("Screenshot_{}", now.format("%Y-%m-%d_%H-%M-%S"));
    let mut path = dir.join(format!("{stem}.png"));
    let mut n = 2;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                path = dir.join(format!("{stem}_{n}.png"));
                n += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Take the whole screen (all monitors) into a new file in `dir`, in a thread; the result
/// comes through `tx`.
pub fn take(dir: PathBuf, tx: Sender<Result<Shot, String>>) {
    let fail = tx.clone();
    let worker = std::thread::Builder::new()
        .name("jantar-screenshot".into())
        .spawn(move || {
            let _ = tx.send(capture(&dir));
        });
    if let Err(e) = worker {
        let _ = fail.send(Err(format!("cannot start a thread: {e}")));
    }
}

/// How long grim may take: a compositor that never answers must not keep the screenshot
/// (or, for Shift+Print, the frozen screens) waiting for ever.
const GRIM_TIMEOUT: Duration = Duration::from_secs(10);

/// Run `cmd` (stdout and stderr piped) and collect what it prints, stopping it after
/// `limit` (an error of kind `TimedOut`).
fn output_within(cmd: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    let mut child = cmd.spawn()?;
    let (out_pipe, err_pipe) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|s| {
        let out = s.spawn(move || read_all(out_pipe));
        let err = s.spawn(move || read_all(err_pipe));
        let deadline = Instant::now() + limit;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                // Stopped, its pipes close and the readers end.
                waited => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(waited
                        .err()
                        .unwrap_or_else(|| std::io::ErrorKind::TimedOut.into()));
                }
            }
        };
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        Ok(std::process::Output {
            status: status?,
            stdout,
            stderr,
        })
    })
}

fn capture(dir: &Path) -> Result<Shot, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path =
        &reserve(dir, chrono::Local::now().naive_local()).map_err(|e| format!("{}: {e}", dir.display()))?;
    log::info!("screenshot: all monitors to {}", path.display());
    let shot = grim(path);
    if shot.is_err() {
        let _ = std::fs::remove_file(path);
    }
    shot
}

/// All a pipe gives until it closes.
fn read_all(pipe: Option<impl std::io::Read>) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(mut p) = pipe {
        let _ = p.read_to_end(&mut buf);
    }
    buf
}

fn grim_error(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "grim is not installed".to_string(),
        std::io::ErrorKind::TimedOut => format!("grim: no picture in {} s", GRIM_TIMEOUT.as_secs()),
        _ => format!("grim: {e}"),
    }
}

fn grim(path: &Path) -> Result<Shot, String> {
    let out = output_within(
        Command::new("grim")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped()),
        GRIM_TIMEOUT,
    )
    .map_err(grim_error)?;
    if !out.status.success() {
        return Err(format!("grim: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let png = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Shot {
        path: Some(path.to_path_buf()),
        copied: copy(&png),
        thumb: image::load_from_memory(&png).ok().map(thumbnail),
    })
}

/// Put a PNG on the clipboard with wl-copy (it stays in the background serving it).
fn copy(png: &[u8]) -> bool {
    use std::io::Write;
    let child = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            log::debug!("screenshot: no clipboard: wl-copy: {e}");
            return false;
        }
    };
    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(png)
    {
        log::debug!("screenshot: wl-copy: {e}");
    }
    child.wait().is_ok_and(|s| s.success())
}

fn thumbnail(img: image::DynamicImage) -> (u32, u32, Vec<u8>) {
    let img = img.thumbnail(THUMB, THUMB).into_rgba8();
    (img.width(), img.height(), img.into_raw())
}

// ---------------------------------------------------------------------------------------
// Frozen pictures of the monitors.

/// A monitor's frozen picture: its place in the layout (logical) and its pixels
/// (premultiplied RGBA at the monitor's own resolution).
pub struct Frame {
    rect: Rect,
    pixmap: Pixmap,
    /// Device pixels per logical pixel: the monitor's own scale when the picture is the size
    /// that scale gives (within a pixel: logical sizes are rounded), else what it works out to.
    scale: f32,
}

impl Frame {
    fn scale(&self) -> f32 {
        self.scale
    }
}

/// The scale of a picture `px` wide of `logical` px, for a monitor at `nominal`.
fn frame_scale(px: (u32, u32), logical: (i32, i32), nominal: f32) -> f32 {
    let near = |p: u32, l: i32| (p as f32 - l as f32 * nominal).abs() <= 1.5;
    if near(px.0, logical.0) && near(px.1, logical.1) {
        nominal
    } else {
        px.0 as f32 / logical.0.max(1) as f32
    }
}

/// What to grab: the monitor's name and its place in the layout.
#[derive(Debug, Clone)]
pub struct GrabTarget {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// The monitor's scale in 120ths.
    pub scale120: u32,
}

/// The monitors' pictures, or why they could not be taken, for the request numbered so
/// (a late answer to a cancelled request is not taken for the next one).
pub type Grabbed = (u64, Result<Vec<Frame>, String>);

/// Take a picture of each monitor, all at once, in a thread; the result comes through `tx`.
pub fn grab(id: u64, targets: Vec<GrabTarget>, tx: Sender<Grabbed>) {
    let fail = tx.clone();
    let worker = std::thread::Builder::new()
        .name("jantar-grab".into())
        .spawn(move || {
            let results: Vec<Result<Frame, String>> = std::thread::scope(|s| {
                let jobs: Vec<_> = targets.iter().map(|t| s.spawn(move || grab_one(t))).collect();
                jobs.into_iter()
                    .map(|j| j.join().unwrap_or_else(|_| Err("grim: thread failed".into())))
                    .collect()
            });
            let _ = tx.send((id, results.into_iter().collect()));
        });
    // The shell waits for an answer: always give one.
    if let Err(e) = worker {
        let _ = fail.send((id, Err(format!("cannot start a thread: {e}"))));
    }
}

/// One monitor, by grim (as a lightly compressed PNG on its stdout).
fn grab_one(t: &GrabTarget) -> Result<Frame, String> {
    let mut grim = Command::new("grim");
    grim.args(["-t", "png", "-l", "0"]);
    if t.name.is_empty() {
        grim.arg("-g").arg(format!("{},{} {}x{}", t.x, t.y, t.w, t.h));
    } else {
        grim.arg("-o").arg(&t.name);
    }
    let out = output_within(
        grim.arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        GRIM_TIMEOUT,
    )
    .map_err(grim_error)?;
    if !out.status.success() {
        return Err(format!("grim: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let img = image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)
        .map_err(|e| format!("grim: {e}"))?
        .into_rgba8();
    let mut pixmap = Pixmap::new(img.width(), img.height()).ok_or("grim: empty picture")?;
    for (d, s) in pixmap
        .pixels_mut()
        .iter_mut()
        .zip(img.as_raw().as_chunks::<4>().0)
    {
        *d = tiny_skia::ColorU8::from_rgba(s[0], s[1], s[2], s[3]).premultiply();
    }
    let scale = frame_scale(
        (pixmap.width(), pixmap.height()),
        (t.w as i32, t.h as i32),
        t.scale120.max(1) as f32 / 120.0,
    );
    Ok(Frame {
        rect: Rect::new(t.x, t.y, t.w, t.h),
        pixmap,
        scale,
    })
}

// ---------------------------------------------------------------------------------------
// The picture of an area: frames and mark-up, at the highest scale of the monitors it
// touches. Gaps between monitors stay transparent.

/// What to do with the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Save,
    Copy,
    /// Enter: both, as Print does.
    Both,
}

/// What the editor ended with.
pub enum Outcome {
    Take(Job),
    Cancel,
}

/// A finished choice: what to compose and what to do with it.
#[derive(Clone)]
pub struct Job {
    action: Action,
    sel: Rect,
    frames: Vec<Arc<Frame>>,
    marks: Vec<Mark>,
}

/// The scale of a picture of `sel`: the highest of the monitors it touches.
fn export_scale(sel: Rect, frames: &[Arc<Frame>]) -> f32 {
    frames
        .iter()
        .filter(|f| f.rect.intersect(sel).is_some())
        .map(|f| f.scale())
        .fold(1.0, f32::max)
}

/// A mark ready for the worker thread: shapes are drawn there, text and numbers were
/// drawn on the main thread (which has the fonts) into small pictures of their own.
enum Op {
    Shape(Mark),
    Sprite { x: i32, y: i32, pm: Pixmap },
}

/// The picture of an area, ready to be composed away from the main thread.
pub struct Prepared {
    action: Action,
    sel: Rect,
    /// The picture's scale.
    k: f32,
    frames: Vec<Arc<Frame>>,
    ops: Vec<Op>,
}

/// The size of a picture of `sel` at scale `k` (px).
fn picture_size(sel: Rect, k: f32) -> (u32, u32) {
    (
        (sel.w() as f32 * k).round().max(1.0) as u32,
        (sel.h() as f32 * k).round().max(1.0) as u32,
    )
}

/// The main thread's part of the picture of `job`: its scale, and the text drawn (little
/// work: the rest is [`compose`]d in a thread).
pub fn prepare(job: Job, text: &mut Text, font: &str) -> Prepared {
    let k = export_scale(job.sel, &job.frames);
    let canvas = picture_size(job.sel, k);
    let view = View {
        ox: job.sel.x0 as f32,
        oy: job.sel.y0 as f32,
        k,
    };
    let ops = job
        .marks
        .into_iter()
        .filter_map(|m| match m {
            Mark::Text { .. } | Mark::Counter { .. } => {
                paint::sprite(&m, view, text, font, canvas).map(|(x, y, pm)| Op::Sprite { x, y, pm })
            }
            m => Some(Op::Shape(m)),
        })
        .collect();
    Prepared {
        action: job.action,
        sel: job.sel,
        k,
        frames: job.frames,
        ops,
    }
}

/// Compose the picture: the frames, then the marks in order (a redaction also covers the
/// marks under it). Any thread.
fn compose(p: &Prepared) -> Option<Pixmap> {
    let (w, h) = picture_size(p.sel, p.k);
    let mut out = Pixmap::new(w, h)?;
    paint_frames(&mut out, p.sel, p.k, &p.frames);
    let view = View {
        ox: p.sel.x0 as f32,
        oy: p.sel.y0 as f32,
        k: p.k,
    };
    for op in &p.ops {
        match op {
            Op::Shape(m) => paint::draw_plain(&mut out, m, view),
            Op::Sprite { x, y, pm } => out.draw_pixmap(
                *x,
                *y,
                pm.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            ),
        }
    }
    Some(out)
}

/// Frames onto `pm`, which shows layout area `sel` at scale `k`.
fn paint_frames(pm: &mut Pixmap, sel: Rect, k: f32, frames: &[Arc<Frame>]) {
    for f in frames.iter().filter(|f| f.rect.intersect(sel).is_some()) {
        let s = k / f.scale();
        let exact = (s - s.round()).abs() < 1e-3 && s >= 1.0;
        let paint = PixmapPaint {
            quality: if exact || (s - 1.0).abs() < 1e-3 {
                FilterQuality::Nearest
            } else {
                FilterQuality::Bicubic
            },
            blend_mode: BlendMode::SourceOver,
            ..PixmapPaint::default()
        };
        let (tx, ty) = ((f.rect.x0 - sel.x0) as f32 * k, (f.rect.y0 - sel.y0) as f32 * k);
        pm.draw_pixmap(
            0,
            0,
            f.pixmap.as_ref(),
            &paint,
            Transform::from_row(s, 0.0, 0.0, s, tx, ty),
            None,
        );
    }
}

/// Compose, encode, save and copy the picture in a thread; the result comes through `tx`.
pub fn finish(p: Prepared, dir: PathBuf, tx: Sender<Result<Shot, String>>) {
    let fail = tx.clone();
    let worker = std::thread::Builder::new()
        .name("jantar-screenshot".into())
        .spawn(move || {
            let result = match compose(&p) {
                Some(pm) => store(&pm, p.action, &dir),
                None => Err("cannot compose the picture".into()),
            };
            let _ = tx.send(result);
        });
    if let Err(e) = worker {
        let _ = fail.send(Err(format!("cannot start a thread: {e}")));
    }
}

fn store(pm: &Pixmap, action: Action, dir: &Path) -> Result<Shot, String> {
    use image::ImageEncoder;
    let mut raw = Vec::with_capacity(pm.data().len());
    for p in pm.pixels() {
        let c = p.demultiply();
        raw.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let img = image::RgbaImage::from_raw(pm.width(), pm.height(), raw).ok_or("bad picture")?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("png: {e}"))?;
    let mut path = None;
    if action != Action::Copy {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let p = reserve(dir, chrono::Local::now().naive_local())
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Err(e) = std::fs::write(&p, &png) {
            let _ = std::fs::remove_file(&p);
            return Err(format!("{}: {e}", p.display()));
        }
        log::info!("screenshot: {}x{} to {}", img.width(), img.height(), p.display());
        path = Some(p);
    }
    let copied = action != Action::Save && copy(&png);
    if action == Action::Copy && !copied {
        return Err("wl-copy is not installed".into());
    }
    Ok(Shot {
        path,
        copied,
        thumb: Some(thumbnail(image::DynamicImage::ImageRgba8(img))),
    })
}

// ---------------------------------------------------------------------------------------
// The editor.

/// A monitor for the editor: the output, its place in the layout and its scale (in 120ths).
pub type Monitor = (WlOutput, Rect, u32);

/// The overlay on one monitor.
struct Part {
    layer: LayerSurface,
    /// The monitor and where it was when its picture was frozen.
    output: WlOutput,
    rect: Rect,
    size: (u32, u32),
    scale: SurfaceScale,
    configured: bool,
    pool: Option<SlotPool>,
    /// The frozen picture at the surface's device size, plain and dimmed.
    cache: Option<Cache>,
}

struct Cache {
    size: (u32, u32),
    plain: Pixmap,
    dim: Pixmap,
}

/// A button of the toolbars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Btn {
    Tool(Tool),
    Color,
    Undo,
    Redo,
    Copy,
    Save,
    Close,
}

impl Btn {
    fn icon(self, color: Color) -> (Icon, Color) {
        match self {
            Btn::Tool(t) => (Icon::Tool(t), color),
            Btn::Color => (Icon::Color, color),
            Btn::Undo => (Icon::Undo, color),
            Btn::Redo => (Icon::Redo, color),
            Btn::Copy => (Icon::Copy, color),
            Btn::Save => (Icon::Save, color),
            Btn::Close => (Icon::Close, color),
        }
    }

    /// Where the button's name is in `State::names` (the tools in order, then the rest).
    fn name_index(self) -> usize {
        match self {
            Btn::Tool(t) => Tool::ALL.iter().position(|&x| x == t).unwrap_or(0),
            Btn::Color => Tool::ALL.len(),
            Btn::Undo => Tool::ALL.len() + 1,
            Btn::Redo => Tool::ALL.len() + 2,
            Btn::Copy => Tool::ALL.len() + 3,
            Btn::Save => Tool::ALL.len() + 4,
            Btn::Close => Tool::ALL.len() + 5,
        }
    }

    /// The key that does the same.
    fn key_name(self) -> Option<String> {
        Some(match self {
            Btn::Tool(t) => t.key().to_ascii_uppercase().to_string(),
            Btn::Color => return None,
            Btn::Undo => "Ctrl+Z".into(),
            Btn::Redo => "Ctrl+Shift+Z".into(),
            Btn::Copy => "Ctrl+C".into(),
            Btn::Save => "Ctrl+S".into(),
            Btn::Close => "Esc".into(),
        })
    }
}

/// How many button names `Select::new` takes: each tool, then color, undo, redo, copy, save, cancel.
pub const NAMES: usize = Tool::ALL.len() + 6;

/// The toolbars' places (layout coordinates).
struct Bars {
    tools: Rect,
    actions: Rect,
    buttons: Vec<(Rect, Btn)>,
}

/// A drag in progress.
#[derive(Debug, Clone, Copy)]
enum Drag {
    None,
    /// A new selection from here.
    New((f64, f64)),
    /// A handle (or the inside) of the selection.
    Handle {
        handle: Handle,
        from: Rect,
        start: (f64, f64),
    },
    /// A mark being drawn.
    Draw((f32, f32)),
}

/// Text being typed.
struct TextEdit {
    at: (f32, f32),
    buf: String,
}

/// Everything but the surfaces, so a part can be drawn while this is read.
struct State {
    frames: Vec<Arc<Frame>>,
    rects: Vec<Rect>,
    bounds: Rect,
    hint: String,
    /// The buttons' names in the user's language (see [`NAMES`]).
    names: Vec<String>,
    sel: Option<Rect>,
    drag: Drag,
    tool: Tool,
    color: Color,
    width: f32,
    marks: Vec<Mark>,
    undone: Vec<Mark>,
    live: Option<Mark>,
    text: Option<TextEdit>,
    counter: u32,
    /// The pointer in the layout; the monitor it is on.
    at: (f64, f64),
    hover: Option<usize>,
    hover_btn: Option<Btn>,
    palette: Option<Rect>,
    toast: Option<(String, Instant)>,
    mods: Modifiers,
    wheel_rest: f64,
    /// The noise of the next pixelate or blur (a new one for every mark).
    seed: u64,
    /// Only an area, no mark-up (`[screenshot] editor = "none"`): it is taken as soon as
    /// it is chosen.
    simple: bool,
}

/// A seed for the redaction's noise that cannot be guessed (else the noise could be
/// taken off again): std's hasher keys come from the system's random numbers.
fn fresh_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish()
}

/// The editor: a frozen, dimmed overlay on every monitor, with the selection clear.
pub struct Select {
    parts: Vec<Part>,
    st: State,
    format: Format,
    last_draw: Instant,
    /// What changed since the last drawing (layout area); everything.
    damage: Option<Rect>,
    all: bool,
    /// The cursor shape wanted, the serial of the last enter, and whether to set it again.
    cursor: Shape,
    serial: u32,
    cursor_dirty: bool,
}

impl Select {
    /// Overlays on `monitors`, each showing its frozen picture from `frames`; `simple`:
    /// only the area is chosen, without the toolbars.
    pub fn new(
        globals: &Globals,
        qh: &QueueHandle<Shell>,
        monitors: Vec<Monitor>,
        frames: Vec<Frame>,
        hint: String,
        names: Vec<String>,
        simple: bool,
    ) -> Self {
        let rects: Vec<Rect> = monitors.iter().map(|m| m.1).collect();
        let bounds = geom::bounds(&rects).unwrap_or(Rect::new(0, 0, 1, 1));
        let parts = monitors
            .into_iter()
            .map(|(output, rect, scale120)| {
                let surface = globals.compositor.create_surface(qh);
                let scale = SurfaceScale::new(globals, qh, &surface, scale120);
                let layer = globals.layer_shell.create_layer_surface(
                    qh,
                    surface,
                    Layer::Overlay,
                    Some("jantar-screenshot"),
                    Some(&output),
                );
                layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
                // Over the panel too.
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
                layer.commit();
                Part {
                    layer,
                    output,
                    rect,
                    size: (rect.w().max(1) as u32, rect.h().max(1) as u32),
                    scale,
                    configured: false,
                    pool: None,
                    cache: None,
                }
            })
            .collect();
        Self {
            parts,
            st: State {
                frames: frames.into_iter().map(Arc::new).collect(),
                rects,
                bounds,
                hint,
                names,
                sel: None,
                drag: Drag::None,
                tool: Tool::Selection,
                color: PALETTE[0],
                width: 4.0,
                marks: Vec::new(),
                undone: Vec::new(),
                live: None,
                text: None,
                counter: 1,
                at: (0.0, 0.0),
                hover: None,
                hover_btn: None,
                palette: None,
                toast: None,
                mods: Modifiers::default(),
                wheel_rest: 0.0,
                seed: fresh_seed(),
                simple,
            },
            format: render::pick_format(&globals.shm),
            last_draw: Instant::now(),
            damage: None,
            all: false,
            cursor: Shape::Crosshair,
            serial: 0,
            cursor_dirty: false,
        }
    }

    pub fn owns(&self, surface: &WlSurface) -> bool {
        self.parts.iter().any(|p| p.layer.wl_surface() == surface)
    }

    /// Whether `output` now differs from what was frozen (the editor must end then). A
    /// monitor the editor does not cover has no frozen picture to go stale.
    pub fn output_changed(&self, output: &WlOutput, rect: Rect) -> bool {
        self.parts.iter().any(|p| p.output == *output && p.rect != rect)
    }

    pub fn configure(
        &mut self,
        globals: &Globals,
        text: &mut Text,
        theme: &Theme,
        surface: &WlSurface,
        size: (u32, u32),
    ) {
        let Some(i) = self.parts.iter().position(|p| p.layer.wl_surface() == surface) else {
            return;
        };
        let part = &mut self.parts[i];
        if size.0 > 0 && size.1 > 0 {
            part.size = size;
        }
        part.configured = true;
        if part.pool.is_none() {
            let (w, h) = (part.scale.device(part.size.0), part.scale.device(part.size.1));
            match SlotPool::new((w * h * 4) as usize, &globals.shm) {
                Ok(p) => part.pool = Some(p),
                Err(e) => log::error!("screenshot: cannot create shm pool: {e}"),
            }
        }
        self.draw_part(i, text, theme);
    }

    /// A fractional scale object told the preferred scale of one of the overlays.
    pub fn fractional_scale(&mut self, obj: &WpFractionalScaleV1, scale120: u32) {
        for p in &mut self.parts {
            if p.scale.is(obj) && p.scale.set(scale120) {
                p.cache = None;
                self.all = true;
            }
        }
    }

    /// The integer scale of one of the overlays changed.
    pub fn integer_scale(&mut self, surface: &WlSurface, factor: i32) {
        for p in &mut self.parts {
            if p.layer.wl_surface() == surface && p.scale.set_integer(factor) {
                p.cache = None;
                self.all = true;
            }
        }
    }

    /// Whether a redraw is waiting (after a scale change).
    pub fn pending(&self) -> bool {
        self.all || self.damage.is_some()
    }

    /// How long until the thickness shown after the wheel goes (the shell then calls
    /// [`Self::expire_toast`] and draws).
    pub fn toast_left(&self) -> Option<Duration> {
        self.st
            .toast
            .as_ref()
            .map(|t| TOAST.saturating_sub(t.1.elapsed()))
    }

    /// Hide the thickness once its time is up.
    pub fn expire_toast(&mut self) {
        if self.st.toast.as_ref().is_some_and(|t| t.1.elapsed() >= TOAST) {
            self.st.toast = None;
            self.all = true;
        }
    }

    /// The cursor shape to set, once, when it changed (with the serial of the last enter).
    pub fn take_cursor(&mut self) -> Option<(u32, Shape)> {
        std::mem::take(&mut self.cursor_dirty).then_some((self.serial, self.cursor))
    }

    // --- Input ---

    /// A pointer event on one of the overlays.
    pub fn pointer(&mut self, ev: &PointerEvent, mods: Modifiers) -> Option<Outcome> {
        let i = self
            .parts
            .iter()
            .position(|p| p.layer.wl_surface() == &ev.surface)?;
        let rect = self.parts[i].rect;
        let p = (
            f64::from(rect.x0) + ev.position.0,
            f64::from(rect.y0) + ev.position.1,
        );
        let before = self.extent();
        self.st.mods = mods;
        let mut out = None;
        match ev.kind {
            PointerEventKind::Enter { serial } => {
                self.serial = serial;
                self.st.hover = Some(i);
                self.st.at = p;
                self.cursor_dirty = true;
                self.motion(p);
                // The hint moves to this monitor.
                self.all |= self.st.sel.is_none();
            }
            PointerEventKind::Leave { .. } => {}
            PointerEventKind::Motion { .. } => {
                self.st.hover = Some(i);
                self.st.at = p;
                self.motion(p);
            }
            PointerEventKind::Press { button: 0x110, .. } => out = self.press(p),
            PointerEventKind::Press { button: 0x111, .. } if !self.st.simple => {
                // Right click: the colors, where the pointer is.
                self.st.commit_text();
                let w = PALETTE.len() as i32 * SWATCH + 16;
                let r = Rect::new(
                    p.0 as i32 - w / 2,
                    p.1 as i32 + 14,
                    w as u32,
                    (SWATCH + 16) as u32,
                );
                self.st.palette = Some(geom::keep_inside(r, self.st.bounds));
                self.all = true;
            }
            PointerEventKind::Press { .. } => {}
            PointerEventKind::Release { button: 0x110, .. } => out = self.release(p),
            PointerEventKind::Axis { vertical, .. } => {
                let d = if vertical.value120 != 0 {
                    f64::from(vertical.value120.signum())
                } else if vertical.discrete != 0 {
                    f64::from(vertical.discrete.signum())
                } else {
                    self.st.wheel_rest += vertical.absolute;
                    let s = (self.st.wheel_rest / 30.0).trunc();
                    self.st.wheel_rest -= s * 30.0;
                    s.signum() * s.abs().min(1.0)
                };
                if d != 0.0 && !self.st.simple {
                    // Up thickens.
                    self.st.width = (self.st.width - d as f32).clamp(1.0, 40.0);
                    let label = format!("{} px", self.st.width as i32);
                    self.st.toast = Some((label, Instant::now()));
                    self.all = true;
                }
            }
            _ => {}
        }
        let hover = self.hover_button();
        if hover != self.st.hover_btn {
            self.st.hover_btn = hover;
            self.all = true;
        }
        self.update_cursor();
        self.mark(before.union_opt(self.extent()));
        out
    }

    fn hover_button(&self) -> Option<Btn> {
        self.st.bar_hit(self.st.at)
    }

    fn update_cursor(&mut self) {
        let shape = self.st.cursor();
        if shape != self.cursor {
            self.cursor = shape;
            self.cursor_dirty = true;
        }
    }

    fn mark(&mut self, r: Option<Rect>) {
        if let Some(r) = r {
            self.damage = Some(self.damage.map_or(r, |d| d.union(r)));
        }
    }

    /// The area the editor's own drawing covers around the selection (the border, the
    /// handles, the label and the toolbars).
    fn extent(&self) -> Option<Rect> {
        self.st.extent()
    }

    fn motion(&mut self, p: (f64, f64)) {
        let st = &mut self.st;
        match st.drag {
            Drag::New(start) => {
                let r = st.new_selection(start, p);
                st.sel = Some(r);
            }
            Drag::Handle { handle, from, start } => {
                let (dx, dy) = ((p.0 - start.0).round() as i32, (p.1 - start.1).round() as i32);
                let mods = geom::Mods {
                    symmetric: st.mods.shift,
                    aspect: st.mods.ctrl,
                };
                let mut r = geom::drag(from, handle, dx, dy, mods, st.bounds);
                if !st.mods.alt {
                    r = geom::clamp(geom::snap_edges(r, handle, &st.rects, SNAP), st.bounds);
                }
                st.sel = Some(r);
            }
            Drag::Draw(start) => st.extend_live(start, (p.0 as f32, p.1 as f32)),
            Drag::None => {}
        }
        if !matches!(st.drag, Drag::None) {
            self.all = true;
        }
    }

    fn press(&mut self, p: (f64, f64)) -> Option<Outcome> {
        let st = &mut self.st;
        self.all = true;
        if let Some(pal) = st.palette.take() {
            if pal.contains(p) {
                let i = ((p.0 - f64::from(pal.x0) - 8.0) / f64::from(SWATCH)).floor();
                if let Some(c) = PALETTE.get(i.max(0.0) as usize)
                    && i >= 0.0
                {
                    st.color = *c;
                }
            }
            return None;
        }
        if let Some(b) = st.bar_hit(p) {
            return self.button(b);
        }
        st.commit_text();
        let pf = (p.0 as f32, p.1 as f32);
        match st.tool {
            _ if st.sel.is_none() => st.drag = Drag::New(p),
            Tool::Selection => {
                st.drag = match st.sel.and_then(|s| geom::hit(s, p, GRAB).map(|h| (s, h))) {
                    Some((from, handle)) => Drag::Handle {
                        handle,
                        from,
                        start: p,
                    },
                    None => Drag::New(p),
                };
            }
            Tool::Text => {
                st.text = Some(TextEdit {
                    at: pf,
                    buf: String::new(),
                });
            }
            Tool::Counter => {
                let size = 8.0 + st.width * 1.5;
                st.marks.push(Mark::Counter {
                    at: pf,
                    n: st.counter,
                    color: st.color,
                    size,
                });
                st.counter += 1;
                st.undone.clear();
            }
            Tool::Pencil | Tool::Marker => {
                st.live = Some(if st.tool == Tool::Pencil {
                    Mark::Pencil {
                        points: vec![pf],
                        color: st.color,
                        width: st.width,
                    }
                } else {
                    Mark::Marker {
                        points: vec![pf],
                        color: st.color,
                        width: st.width,
                    }
                });
                st.drag = Drag::Draw(pf);
            }
            _ => {
                st.live = Mark::two_point(st.tool, pf, pf, st.color, st.width, st.seed);
                st.drag = Drag::Draw(pf);
            }
        }
        None
    }

    fn release(&mut self, p: (f64, f64)) -> Option<Outcome> {
        let st = &mut self.st;
        self.all = true;
        match std::mem::replace(&mut st.drag, Drag::None) {
            Drag::New(start) => {
                let dragged = (p.0 - start.0).abs().max((p.1 - start.1).abs()) >= CLICK;
                if dragged {
                    st.sel = Some(st.new_selection(start, p));
                } else {
                    // A click: the monitor under it, to be changed as any selection.
                    st.sel = geom::monitor_at(p, &st.rects).map(|i| st.rects[i]).or(st.sel);
                }
                if st.simple && st.sel.is_some() {
                    return self.finish(Action::Both);
                }
            }
            Drag::Draw(_) => {
                if let Some(m) = st.live.take()
                    && !m.is_tiny()
                {
                    st.marks.push(m);
                    st.undone.clear();
                    st.seed = fresh_seed();
                }
            }
            Drag::Handle { .. } | Drag::None => {}
        }
        None
    }

    /// A toolbar button pressed.
    fn button(&mut self, b: Btn) -> Option<Outcome> {
        match b {
            Btn::Tool(t) => self.st.tool = t,
            Btn::Color => {
                let at = self.st.at;
                let w = PALETTE.len() as i32 * SWATCH + 16;
                let r = Rect::new(
                    at.0 as i32 - w / 2,
                    at.1 as i32 + 20,
                    w as u32,
                    (SWATCH + 16) as u32,
                );
                self.st.palette = Some(geom::keep_inside(r, self.st.bounds));
            }
            Btn::Undo => self.st.undo(),
            Btn::Redo => self.st.redo(),
            Btn::Copy => return self.finish(Action::Copy),
            Btn::Save => return self.finish(Action::Save),
            Btn::Close => return Some(Outcome::Cancel),
        }
        self.all = true;
        None
    }

    fn finish(&mut self, action: Action) -> Option<Outcome> {
        self.st.commit_text();
        // No selection: everything, as Flameshot copies the whole desktop.
        let sel = self.st.sel.unwrap_or(self.st.bounds);
        Some(Outcome::Take(Job {
            action,
            sel,
            frames: self.st.frames.clone(),
            marks: self.st.marks.clone(),
        }))
    }

    /// A key pressed on the overlay.
    pub fn key(&mut self, ev: &KeyEvent, mods: Modifiers) -> Option<Outcome> {
        let before = self.extent();
        self.st.mods = mods;
        let out = self.key_inner(ev, mods);
        self.update_cursor();
        self.all = true;
        self.mark(before.union_opt(self.extent()));
        out
    }

    fn key_inner(&mut self, ev: &KeyEvent, mods: Modifiers) -> Option<Outcome> {
        let st = &mut self.st;
        let sym = ev.keysym;
        let enter = matches!(sym, Keysym::Return | Keysym::KP_Enter);
        if st.palette.is_some() {
            if sym == Keysym::Escape {
                st.palette = None;
            }
            return None;
        }
        if let Some(t) = st.text.as_mut() {
            match sym {
                Keysym::Escape => st.text = None,
                Keysym::Return | Keysym::KP_Enter if mods.ctrl => st.commit_text(),
                Keysym::Return | Keysym::KP_Enter => t.buf.push('\n'),
                Keysym::BackSpace => {
                    t.buf.pop();
                }
                _ => {
                    if let Some(s) = ev.utf8.as_deref()
                        && !mods.ctrl
                        && s.chars().all(|c| !c.is_control())
                    {
                        t.buf.push_str(s);
                    }
                }
            }
            return None;
        }
        let ch = sym.key_char().map(|c| c.to_ascii_lowercase());
        if sym == Keysym::Escape {
            return Some(Outcome::Cancel);
        }
        if enter {
            return self.finish(Action::Both);
        }
        if mods.ctrl {
            match ch {
                Some('c') => return self.finish(Action::Copy),
                Some('s') => return self.finish(Action::Save),
                Some('q') => return Some(Outcome::Cancel),
                Some('z') if mods.shift => st.redo(),
                Some('z') => st.undo(),
                Some('y') => st.redo(),
                Some('a') => st.sel = Some(st.bounds),
                _ if sym == Keysym::BackSpace => {
                    st.sel = None;
                    st.marks.clear();
                    st.undone.clear();
                    st.counter = 1;
                    st.tool = Tool::Selection;
                }
                _ => {}
            }
            if mods.shift && st.sel.is_some() {
                // Ctrl+Shift+arrows: symmetric, 2 px.
                if let Some((dx, dy)) = arrow(sym) {
                    st.nudge(dx, dy, true, 2);
                }
            }
            return None;
        }
        if let Some((dx, dy)) = arrow(sym) {
            let step = if mods.alt { 10 } else { 1 };
            st.nudge(dx, dy, mods.shift, step);
            return None;
        }
        if st.sel.is_some()
            && !st.simple
            && let Some(t) = ch.and_then(Tool::from_key)
        {
            st.tool = t;
        }
        None
    }

    // --- Drawing ---

    /// Draw after input, unless the last drawing was too recent (then the caller asks
    /// again after [`FRAME`]); true when drawn (or nothing to draw).
    pub fn draw_if_due(&mut self, text: &mut Text, theme: &Theme) -> bool {
        if !self.pending() {
            return true;
        }
        if self.last_draw.elapsed() < FRAME {
            return false;
        }
        self.expire_toast();
        let damage = self.damage.take();
        let all = std::mem::take(&mut self.all);
        for i in 0..self.parts.len() {
            let r = self.parts[i].rect;
            // Selection changes touch the monitors under them; the rest, all.
            if all || damage.is_some_and(|d| d.intersect(r).is_some()) {
                self.draw_part(i, text, theme);
            }
        }
        self.last_draw = Instant::now();
        true
    }

    fn draw_part(&mut self, i: usize, text: &mut Text, theme: &Theme) {
        let format = self.format;
        let part = &mut self.parts[i];
        if !part.configured {
            return;
        }
        let Some(pm) = render_part(part, &self.st, i, text, theme) else {
            return;
        };
        let surface = part.layer.wl_surface().clone();
        let target = part.scale.target(part.size);
        if let Some(pool) = &mut part.pool {
            render::present(pool, format, &surface, &pm, target, &[]);
        }
    }
}

/// The arrow keys as a step.
fn arrow(sym: Keysym) -> Option<(i32, i32)> {
    match sym {
        Keysym::Left => Some((-1, 0)),
        Keysym::Right => Some((1, 0)),
        Keysym::Up => Some((0, -1)),
        Keysym::Down => Some((0, 1)),
        _ => None,
    }
}

trait UnionOpt {
    fn union_opt(self, o: Option<Rect>) -> Option<Rect>;
}

impl UnionOpt for Option<Rect> {
    fn union_opt(self, o: Option<Rect>) -> Option<Rect> {
        match (self, o) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }
}

impl State {
    /// A button's tooltip: its name, and the key for it.
    fn tip(&self, b: Btn) -> Option<String> {
        let name = self.names.get(b.name_index())?;
        Some(match b.key_name() {
            Some(k) => format!("{name} ({k})"),
            None => name.clone(),
        })
    }

    fn undo(&mut self) {
        if let Some(m) = self.marks.pop() {
            if matches!(m, Mark::Counter { .. }) {
                self.counter = self.counter.saturating_sub(1).max(1);
            }
            self.undone.push(m);
        }
    }

    fn redo(&mut self) {
        if let Some(m) = self.undone.pop() {
            if matches!(m, Mark::Counter { .. }) {
                self.counter += 1;
            }
            self.marks.push(m);
        }
    }

    fn commit_text(&mut self) {
        if let Some(t) = self.text.take() {
            let m = Mark::Text {
                at: t.at,
                text: t.buf,
                color: self.color,
                size: 12.0 + self.width * 3.0,
            };
            if !m.is_tiny() {
                self.marks.push(m);
                self.undone.clear();
            }
        }
    }

    /// The selection from dragging `start` to `p`, with the edges pulled to the monitors'.
    fn new_selection(&self, start: (f64, f64), p: (f64, f64)) -> Rect {
        let b = self.bounds;
        let cl = |v: f64, lo: i32, hi: i32| v.clamp(f64::from(lo), f64::from(hi));
        let (sx, sy) = (cl(start.0, b.x0, b.x1), cl(start.1, b.y0, b.y1));
        let (px, py) = (cl(p.0, b.x0, b.x1), cl(p.1, b.y0, b.y1));
        let mut r = Rect {
            x0: sx.min(px).floor() as i32,
            y0: sy.min(py).floor() as i32,
            x1: sx.max(px).ceil() as i32,
            y1: sy.max(py).ceil() as i32,
        };
        if !self.mods.alt {
            let (x0, y0) = geom::snap_point((r.x0, r.y0), &self.rects, SNAP);
            let (x1, y1) = geom::snap_point((r.x1, r.y1), &self.rects, SNAP);
            r = Rect { x0, y0, x1, y1 };
        }
        geom::clamp(r, b)
    }

    /// Arrow keys: move the selection, or resize it (Shift; symmetric with `sym`).
    fn nudge(&mut self, dx: i32, dy: i32, resize: bool, step: i32) {
        let Some(sel) = self.sel else {
            return;
        };
        let (dx, dy) = (dx * step, dy * step);
        let r = if resize {
            let handle = match (dx.signum(), dy.signum()) {
                (_, 0) => Handle::E,
                _ => Handle::S,
            };
            let sym = self.mods.ctrl;
            geom::drag(
                sel,
                handle,
                dx,
                dy,
                geom::Mods {
                    symmetric: sym,
                    aspect: false,
                },
                self.bounds,
            )
        } else {
            geom::drag(sel, Handle::Inside, dx, dy, geom::Mods::default(), self.bounds)
        };
        self.sel = Some(r);
    }

    /// The live mark, from `start` to `to`.
    fn extend_live(&mut self, start: (f32, f32), to: (f32, f32)) {
        let ctrl = self.mods.ctrl;
        match &mut self.live {
            Some(Mark::Pencil { points, .. }) => points.push(to),
            Some(Mark::Marker { points, .. }) => {
                if ctrl {
                    points.truncate(1);
                    let a = points.first().copied().unwrap_or(start);
                    points.push(paint::straighten(a, to));
                } else {
                    points.push(to);
                }
            }
            _ => {
                let to = match self.tool {
                    Tool::Line | Tool::Arrow if ctrl => paint::straighten(start, to),
                    Tool::Rectangle | Tool::Box | Tool::Circle if ctrl => paint::square(start, to),
                    _ => to,
                };
                self.live = Mark::two_point(self.tool, start, to, self.color, self.width, self.seed);
            }
        }
    }

    /// The toolbars, when there is a selection and it is not being dragged.
    fn bars(&self) -> Option<Bars> {
        if self.simple {
            return None;
        }
        let sel = self.sel?;
        if matches!(self.drag, Drag::New(_) | Drag::Handle { .. }) {
            return None;
        }
        let mon = self.rects[geom::main_monitor(sel, &self.rects)?];
        let tools: Vec<Btn> = Tool::ALL
            .iter()
            .map(|&t| Btn::Tool(t))
            .chain([Btn::Color, Btn::Undo, Btn::Redo])
            .collect();
        let actions = [Btn::Close, Btn::Save, Btn::Copy];
        let step = BTN + BTN_GAP;
        let size = |n: usize| (n as i32 * step - BTN_GAP).max(0);
        let (tools_r, actions_r) = geom::place_bars(
            sel,
            mon,
            (size(tools.len()), BTN),
            (BTN, size(actions.len())),
            BAR_GAP,
        );
        let mut buttons = Vec::new();
        for (i, b) in tools.into_iter().enumerate() {
            buttons.push((
                Rect::new(tools_r.x0 + i as i32 * step, tools_r.y0, BTN as u32, BTN as u32),
                b,
            ));
        }
        for (i, b) in actions.into_iter().enumerate() {
            buttons.push((
                Rect::new(
                    actions_r.x0,
                    actions_r.y0 + i as i32 * step,
                    BTN as u32,
                    BTN as u32,
                ),
                b,
            ));
        }
        Some(Bars {
            tools: tools_r,
            actions: actions_r,
            buttons,
        })
    }

    fn bar_hit(&self, p: (f64, f64)) -> Option<Btn> {
        self.bars()?
            .buttons
            .into_iter()
            .find(|(r, _)| r.contains(p))
            .map(|(_, b)| b)
    }

    /// Where the editor draws around the selection.
    fn extent(&self) -> Option<Rect> {
        let sel = self.sel?;
        let mut r = Rect {
            y0: sel.y0 - 48,
            ..sel.inflate(12)
        };
        if let Some(b) = self.bars() {
            r = r.union(b.tools).union(b.actions);
        }
        Some(r.inflate(BAR_GAP))
    }

    /// The cursor for what is under the pointer.
    fn cursor(&self) -> Shape {
        if self.bar_hit(self.at).is_some() || self.palette.is_some_and(|p| p.contains(self.at)) {
            return Shape::Pointer;
        }
        let grab = |h: Handle| match h {
            Handle::N => Shape::NResize,
            Handle::S => Shape::SResize,
            Handle::E => Shape::EResize,
            Handle::W => Shape::WResize,
            Handle::NE => Shape::NeResize,
            Handle::NW => Shape::NwResize,
            Handle::SE => Shape::SeResize,
            Handle::SW => Shape::SwResize,
            Handle::Inside => Shape::Move,
        };
        match self.drag {
            Drag::Handle {
                handle: Handle::Inside,
                ..
            } => return Shape::Grabbing,
            Drag::Handle { handle, .. } => return grab(handle),
            _ => {}
        }
        match (self.tool, self.sel) {
            (Tool::Selection, Some(sel)) => geom::hit(sel, self.at, GRAB).map_or(Shape::Crosshair, grab),
            (Tool::Text, Some(_)) => Shape::Text,
            _ => Shape::Crosshair,
        }
    }
}

/// One monitor's overlay, drawn: its frozen picture dimmed, the selection clear with the
/// marks on it, the border, the handles, the label and the toolbars.
fn render_part(part: &mut Part, st: &State, index: usize, text: &mut Text, theme: &Theme) -> Option<Pixmap> {
    let size = (part.scale.device(part.size.0), part.scale.device(part.size.1));
    if part.cache.as_ref().is_none_or(|c| c.size != size) {
        part.cache = Some(build_cache(&st.frames[index], size)?);
    }
    let cache = part.cache.as_ref()?;
    let mut pm = cache.dim.clone();
    let k = size.0 as f32 / part.rect.w().max(1) as f32;
    // Layout -> this pixmap.
    let view = View {
        ox: part.rect.x0 as f32,
        oy: part.rect.y0 as f32,
        k,
    };
    let font = theme.font.as_str();
    let accent = theme.accent;
    let clip = UiRect {
        x: 0,
        y: 0,
        w: pm.width(),
        h: pm.height(),
    };
    let st_text = |px: f32, color: Color| Style { font, px, color };
    let label_px = theme.font_size.get() as f32 * k * 1.1;
    let white = Color::rgb(255, 255, 255);

    // The selection: the clear picture with the marks, cut to this monitor.
    if let Some(sel) = st.sel
        && let Some(vis) = sel.intersect(part.rect)
    {
        let dev = |v: i32, o: i32| ((v - o) as f32 * k).round() as i32;
        let (x0, y0) = (dev(vis.x0, part.rect.x0).max(0), dev(vis.y0, part.rect.y0).max(0));
        let (x1, y1) = (
            dev(vis.x1, part.rect.x0).min(size.0 as i32),
            dev(vis.y1, part.rect.y0).min(size.1 as i32),
        );
        if x1 > x0
            && y1 > y0
            && let Some(mut layer) = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)
        {
            layer.draw_pixmap(
                -x0,
                -y0,
                cache.plain.as_ref(),
                &PixmapPaint {
                    blend_mode: BlendMode::Source,
                    ..PixmapPaint::default()
                },
                Transform::identity(),
                None,
            );
            // Marks in the layer's own pixels.
            let lv = View {
                ox: part.rect.x0 as f32 + x0 as f32 / k,
                oy: part.rect.y0 as f32 + y0 as f32 / k,
                k,
            };
            paint::draw(&mut layer, &st.marks, lv, text, font);
            if let Some(live) = &st.live {
                paint::draw_one(&mut layer, live, lv, text, font);
            }
            if let Some(t) = &st.text {
                let m = Mark::Text {
                    at: t.at,
                    text: format!("{}|", t.buf),
                    color: st.color,
                    size: 12.0 + st.width * 3.0,
                };
                paint::draw_one(&mut layer, &m, lv, text, font);
            }
            pm.draw_pixmap(
                x0,
                y0,
                layer.as_ref(),
                &PixmapPaint {
                    blend_mode: BlendMode::Source,
                    ..PixmapPaint::default()
                },
                Transform::identity(),
                None,
            );
        }
        // The border (its full rectangle: it continues on the next monitor) and handles.
        let (a, b) = (
            view.pt((sel.x0 as f32, sel.y0 as f32)),
            view.pt((sel.x1 as f32, sel.y1 as f32)),
        );
        if let Some(r) = tiny_skia::Rect::from_ltrb(a.0, a.1, b.0, b.1) {
            let mut p = Paint::default();
            p.set_color_rgba8(accent.r, accent.g, accent.b, 255);
            let stroke = Stroke {
                width: 1.5 * k,
                ..Stroke::default()
            };
            pm.stroke_path(
                &tiny_skia::PathBuilder::from_rect(r),
                &p,
                &stroke,
                Transform::identity(),
                None,
            );
        }
        if !matches!(st.drag, Drag::Draw(_)) {
            for h in Handle::EDGES {
                let pt = h.point(sel);
                let c = view.pt((pt.0 as f32, pt.1 as f32));
                if let Some(path) = tiny_skia::PathBuilder::from_circle(c.0, c.1, 4.5 * k) {
                    let mut p = Paint {
                        anti_alias: true,
                        ..Paint::default()
                    };
                    p.set_color_rgba8(accent.r, accent.g, accent.b, 255);
                    pm.fill_path(
                        &path,
                        &p,
                        tiny_skia::FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                    p.set_color_rgba8(255, 255, 255, 255);
                    let ring = Stroke {
                        width: 1.2 * k,
                        ..Stroke::default()
                    };
                    pm.stroke_path(&path, &p, &ring, Transform::identity(), None);
                }
            }
        }
        // The size, in the saved picture's pixels, above the selection on its main monitor.
        if geom::main_monitor(sel, &st.rects) == Some(index) {
            let ek = export_scale(sel, &st.frames);
            let label = format!(
                "{} × {}",
                (sel.w() as f32 * ek).round(),
                (sel.h() as f32 * ek).round()
            );
            let sty = st_text(label_px, white);
            let (tw, th) = text.measure(&label, &sty);
            let pad = (6.0 * k) as i32;
            let (lx, below) = (a.0 as i32, a.1 as i32 - th as i32 - 2 * pad);
            let ly = if below >= pad { below } else { a.1 as i32 + pad };
            let lx = lx.clamp(pad, (pm.width() as i32 - tw as i32 - 2 * pad).max(pad));
            render::fill_rounded(
                &mut pm,
                (lx - pad) as f32,
                (ly - pad / 2) as f32,
                (tw as i32 + 2 * pad) as f32,
                (th as i32 + pad) as f32,
                4.0 * k,
                Color {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 170,
                },
            );
            text.draw(&mut pm, &label, &sty, lx, ly, clip);
        }
    } else if st.sel.is_none() && st.hover.is_none_or(|h| h == index) {
        // The hint, in the middle of the monitor the pointer is on.
        let sty = st_text(label_px * 1.05, white);
        let (tw, th) = text.measure(&st.hint, &sty);
        let (x, y) = ((clip.w as i32 - tw as i32) / 2, (clip.h as i32 - th as i32) / 2);
        text.draw(&mut pm, &st.hint, &sty, x, y, clip);
    }

    // The toolbars, on the monitor that holds most of the selection.
    if let (Some(bars), Some(sel)) = (st.bars(), st.sel)
        && geom::main_monitor(sel, &st.rects) == Some(index)
    {
        for (r, b) in &bars.buttons {
            draw_button(&mut pm, view, *r, *b, st, accent);
        }
        if let Some(b) = st.hover_btn
            && let Some(tip) = st.tip(b)
            && let Some((r, _)) = bars.buttons.iter().find(|(_, x)| *x == b)
        {
            let sty = st_text(label_px * 0.9, white);
            let (tw, th) = text.measure(&tip, &sty);
            let c = view.pt(((r.x0 + r.x1) as f32 / 2.0, r.y0 as f32));
            let pad = (5.0 * k) as i32;
            let x = (c.0 as i32 - tw as i32 / 2).clamp(pad, (pm.width() as i32 - tw as i32 - pad).max(pad));
            let up = c.1 as i32 - th as i32 - 3 * pad;
            let y = if up > pad {
                up
            } else {
                view.pt((0.0, r.y1 as f32)).1 as i32 + pad
            };
            render::fill_rounded(
                &mut pm,
                (x - pad) as f32,
                (y - pad / 2) as f32,
                (tw as i32 + 2 * pad) as f32,
                (th as i32 + pad) as f32,
                4.0 * k,
                Color {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 200,
                },
            );
            text.draw(&mut pm, &tip, &sty, x, y, clip);
        }
    }

    // The colors.
    if let Some(pal) = st.palette {
        let a = view.pt((pal.x0 as f32, pal.y0 as f32));
        render::fill_rounded(
            &mut pm,
            a.0,
            a.1,
            pal.w() as f32 * k,
            pal.h() as f32 * k,
            8.0 * k,
            Color {
                r: 20,
                g: 20,
                b: 20,
                a: 225,
            },
        );
        for (i, c) in PALETTE.iter().enumerate() {
            let cx = a.0 + (8.0 + SWATCH as f32 * (i as f32 + 0.5)) * k;
            let cy = a.1 + pal.h() as f32 * k / 2.0;
            if let Some(path) = tiny_skia::PathBuilder::from_circle(cx, cy, (SWATCH as f32 / 2.0 - 3.0) * k) {
                let mut p = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                p.set_color_rgba8(c.r, c.g, c.b, 255);
                pm.fill_path(
                    &path,
                    &p,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                p.set_color_rgba8(255, 255, 255, if *c == st.color { 255 } else { 90 });
                let ring = Stroke {
                    width: if *c == st.color { 2.5 * k } else { 1.0 * k },
                    ..Stroke::default()
                };
                pm.stroke_path(&path, &p, &ring, Transform::identity(), None);
            }
        }
    }

    // The thickness, after the wheel.
    if let Some((label, _)) = &st.toast
        && st.hover == Some(index)
    {
        let sty = st_text(label_px, white);
        let (tw, th) = text.measure(label, &sty);
        let c = view.pt((st.at.0 as f32 + 18.0, st.at.1 as f32 + 18.0));
        let pad = (6.0 * k) as i32;
        render::fill_rounded(
            &mut pm,
            c.0 - pad as f32,
            c.1 - pad as f32 / 2.0,
            (tw as i32 + 2 * pad) as f32,
            (th as i32 + pad) as f32,
            4.0 * k,
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 190,
            },
        );
        text.draw(&mut pm, label, &sty, c.0 as i32, c.1 as i32, clip);
    }
    Some(pm)
}

/// One round toolbar button.
fn draw_button(pm: &mut Pixmap, view: View, r: Rect, b: Btn, st: &State, accent: Color) {
    let k = view.k;
    let c = view.pt(((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0));
    let radius = BTN as f32 / 2.0 * k;
    let active = matches!(b, Btn::Tool(t) if t == st.tool);
    let disabled = (b == Btn::Undo && st.marks.is_empty()) || (b == Btn::Redo && st.undone.is_empty());
    let hot = st.hover_btn == Some(b);
    let shade = |v: u8, up: u8| v.saturating_add(up);
    let fill = if hot {
        Color {
            r: shade(accent.r, 28),
            g: shade(accent.g, 28),
            b: shade(accent.b, 28),
            a: 255,
        }
    } else if active {
        Color {
            r: accent.r / 2,
            g: accent.g / 2,
            b: accent.b / 2,
            a: 255,
        }
    } else {
        accent
    };
    let Some(path) = tiny_skia::PathBuilder::from_circle(c.0, c.1, radius) else {
        return;
    };
    let mut p = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    p.set_color_rgba8(fill.r, fill.g, fill.b, if disabled { 120 } else { 235 });
    pm.fill_path(
        &path,
        &p,
        tiny_skia::FillRule::Winding,
        Transform::identity(),
        None,
    );
    if active {
        p.set_color_rgba8(255, 255, 255, 255);
        let ring = Stroke {
            width: 2.0 * k,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &p, &ring, Transform::identity(), None);
    }
    let white = Color {
        r: 255,
        g: 255,
        b: 255,
        a: if disabled { 130 } else { 255 },
    };
    let (icon, col) = b.icon(white);
    paint::icon(pm, icon, c, radius * 1.15, col, st.color);
}

/// A frozen picture at `size` device px, plain and dimmed.
fn build_cache(frame: &Frame, size: (u32, u32)) -> Option<Cache> {
    let mut plain = Pixmap::new(size.0, size.1)?;
    let (sx, sy) = (
        size.0 as f32 / frame.pixmap.width() as f32,
        size.1 as f32 / frame.pixmap.height() as f32,
    );
    // Within a pixel of the surface's size: shown as it is (no resampling blur).
    let (dw, dh) = (
        (i64::from(size.0) - i64::from(frame.pixmap.width())).abs(),
        (i64::from(size.1) - i64::from(frame.pixmap.height())).abs(),
    );
    let exact = dw <= 1 && dh <= 1;
    let (sx, sy) = if exact { (1.0, 1.0) } else { (sx, sy) };
    let paint = PixmapPaint {
        quality: if exact {
            FilterQuality::Nearest
        } else {
            FilterQuality::Bilinear
        },
        blend_mode: BlendMode::Source,
        ..PixmapPaint::default()
    };
    plain.draw_pixmap(
        0,
        0,
        frame.pixmap.as_ref(),
        &paint,
        Transform::from_row(sx, 0.0, 0.0, sy, 0.0, 0.0),
        None,
    );
    let mut dim = plain.clone();
    let mut p = Paint::default();
    p.set_color_rgba8(0, 0, 0, DIM);
    let full = tiny_skia::Rect::from_xywh(0.0, 0.0, size.0 as f32, size.1 as f32)?;
    dim.fill_rect(full, &p, Transform::identity(), None);
    Some(Cache { size, plain, dim })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_do_not_clash() {
        let dir = std::env::temp_dir().join(format!("jantar-shots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 13)
            .and_then(|d| d.and_hms_opt(1, 2, 3))
            .expect("a date");
        let first = reserve(&dir, now).expect("reserved");
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some("Screenshot_2026-12-13_01-02-03.png")
        );
        let second = reserve(&dir, now).expect("reserved");
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("Screenshot_2026-12-13_01-02-03_2.png")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A frame filled with one color.
    fn frame(rect: Rect, k: f32, c: [u8; 4]) -> Arc<Frame> {
        let mut pixmap =
            Pixmap::new((rect.w() as f32 * k) as u32, (rect.h() as f32 * k) as u32).expect("pixmap");
        for p in pixmap.pixels_mut() {
            *p = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
        }
        Arc::new(Frame {
            rect,
            pixmap,
            scale: k,
        })
    }

    fn job(sel: Rect, frames: Vec<Arc<Frame>>) -> Job {
        Job {
            action: Action::Copy,
            sel,
            frames,
            marks: Vec::new(),
        }
    }

    /// The picture of `job` as it is saved.
    fn render(job: &Job, text: &mut Text, font: &str) -> Option<Pixmap> {
        compose(&prepare(job.clone(), text, font))
    }

    fn px(pm: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let c = pm.pixel(x, y).expect("pixel").demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }

    #[test]
    fn an_area_across_two_scales_keeps_the_higher_one_and_the_seam() {
        // 1x red on the left (0..100), 2x blue on the right (100..200), 50 tall.
        let red = frame(Rect::new(0, 0, 100, 50), 1.0, [255, 0, 0, 255]);
        let blue = frame(Rect::new(100, 0, 100, 50), 2.0, [0, 0, 255, 255]);
        let mut text = Text::new();
        let out = render(
            &job(Rect::new(80, 10, 40, 20), vec![red, blue]),
            &mut text,
            "sans-serif",
        )
        .expect("picture");
        // 40x20 logical at the higher scale (2): 80x40; the seam at logical 100 = px 40.
        assert_eq!((out.width(), out.height()), (80, 40));
        assert_eq!(px(&out, 10, 10), [255, 0, 0, 255]);
        assert_eq!(px(&out, 39, 10), [255, 0, 0, 255]);
        assert_eq!(px(&out, 40, 10), [0, 0, 255, 255]);
        assert_eq!(px(&out, 70, 30), [0, 0, 255, 255]);
    }

    #[test]
    fn gaps_between_monitors_are_transparent() {
        // A 100x100 monitor and a 100x60 one beside it: the area below the second is a gap.
        let a = frame(Rect::new(0, 0, 100, 100), 1.0, [10, 20, 30, 255]);
        let b = frame(Rect::new(100, 0, 100, 60), 1.0, [200, 100, 50, 255]);
        let mut text = Text::new();
        let out = render(
            &job(Rect::new(90, 50, 20, 30), vec![a, b]),
            &mut text,
            "sans-serif",
        )
        .expect("picture");
        assert_eq!(px(&out, 5, 5), [10, 20, 30, 255]);
        assert_eq!(px(&out, 15, 5), [200, 100, 50, 255]);
        // Below the second monitor (layout y >= 60 at x >= 100): nothing.
        assert_eq!(px(&out, 15, 25)[3], 0);
        assert_eq!(px(&out, 5, 25), [10, 20, 30, 255]);
    }

    #[test]
    fn a_picture_on_one_monitor_is_that_monitors_own_pixels() {
        let f = frame(Rect::new(0, 0, 60, 40), 1.5, [1, 2, 3, 255]);
        let mut text = Text::new();
        let out = render(&job(Rect::new(0, 0, 60, 40), vec![f]), &mut text, "sans-serif").expect("picture");
        assert_eq!((out.width(), out.height()), (90, 60));
    }

    #[test]
    fn redaction_is_in_the_saved_pixels() {
        // Black and white columns; a pixelate over them leaves no column.
        let mut f = Frame {
            rect: Rect::new(0, 0, 64, 32),
            pixmap: Pixmap::new(64, 32).expect("pixmap"),
            scale: 1.0,
        };
        for (i, p) in f.pixmap.pixels_mut().iter_mut().enumerate() {
            let v = if (i % 64) % 2 == 0 { 0 } else { 255 };
            *p = tiny_skia::ColorU8::from_rgba(v, v, v, 255).premultiply();
        }
        let mut j = job(Rect::new(0, 0, 64, 32), vec![Arc::new(f)]);
        j.marks.push(Mark::Pixelate {
            a: (0.0, 0.0),
            b: (64.0, 32.0),
            block: 8.0,
            seed: 3,
        });
        let mut text = Text::new();
        let out = render(&j, &mut text, "sans-serif").expect("picture");
        let c = |x| i32::from(px(&out, x, 5)[0]);
        // One block: one color, the stripes' average give or take the noise.
        assert!((0..8).all(|x| c(x) == c(0)));
        assert!((100..=155).contains(&c(2)), "{}", c(2));
    }

    #[test]
    fn text_and_numbers_are_in_the_saved_pixels_as_on_screen() {
        // The marks drawn straight onto the picture (as the overlay does) and through
        // sprites (as the saved picture is) give the same pixels.
        let f = frame(Rect::new(0, 0, 200, 100), 1.5, [40, 90, 160, 255]);
        let mut j = job(Rect::new(10, 5, 180, 90), vec![f]);
        j.marks = vec![
            Mark::Text {
                at: (20.0, 15.0),
                text: "Jantar\nżółw".into(),
                color: Color::rgb(255, 255, 0),
                size: 18.0,
            },
            Mark::Counter {
                at: (150.0, 60.0),
                n: 12,
                color: Color::rgb(224, 27, 36),
                size: 14.0,
            },
            // A number cut by the picture's edge.
            Mark::Counter {
                at: (12.0, 92.0),
                n: 3,
                color: Color::rgb(255, 255, 255),
                size: 14.0,
            },
        ];
        let mut text = Text::new();
        let out = render(&j, &mut text, "sans-serif").expect("picture");
        let k = export_scale(j.sel, &j.frames);
        let (w, h) = picture_size(j.sel, k);
        let mut direct = Pixmap::new(w, h).expect("pixmap");
        paint_frames(&mut direct, j.sel, k, &j.frames);
        let view = View {
            ox: j.sel.x0 as f32,
            oy: j.sel.y0 as f32,
            k,
        };
        paint::draw(&mut direct, &j.marks, view, &mut text, "sans-serif");
        let differ = out
            .data()
            .iter()
            .zip(direct.data())
            .filter(|(a, b)| a.abs_diff(**b) > 2)
            .count();
        assert!(differ < 40, "{differ} bytes differ");
        assert_ne!(
            out.data(),
            {
                let mut bare = Pixmap::new(w, h).expect("pixmap");
                paint_frames(&mut bare, j.sel, k, &j.frames);
                bare
            }
            .data()
        );
    }
}
