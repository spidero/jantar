//! Icon lookup by the freedesktop Icon Theme Specification: the user's theme, the themes
//! it inherits, `hicolor`, then `/usr/share/pixmaps`; PNG and SVG files, rendered to a
//! premultiplied RGBA [`Pixmap`] of the asked size.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tiny_skia::Pixmap;

use crate::dirs;
use crate::ini::KeyFile;

/// File types looked for, in order of preference.
const EXTENSIONS: [&str; 2] = ["png", "svg"];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Debug)]
struct Dir {
    path: String,
    size: u32,
    scale: u32,
    kind: Kind,
    min: u32,
    max: u32,
    threshold: u32,
}

impl Dir {
    fn matches(&self, size: u32, scale: u32) -> bool {
        if self.scale != scale {
            return false;
        }
        match self.kind {
            Kind::Fixed => self.size == size,
            Kind::Scalable => (self.min..=self.max).contains(&size),
            Kind::Threshold => self.size.abs_diff(size) <= self.threshold,
        }
    }

    fn distance(&self, size: u32, scale: u32) -> u32 {
        let want = size * scale;
        match self.kind {
            Kind::Fixed => (self.size * self.scale).abs_diff(want),
            Kind::Scalable => {
                if want < self.min * self.scale {
                    self.min * self.scale - want
                } else {
                    want.saturating_sub(self.max * self.scale)
                }
            }
            Kind::Threshold => {
                let (lo, hi) = (
                    self.size.saturating_sub(self.threshold) * self.scale,
                    (self.size + self.threshold) * self.scale,
                );
                if want < lo {
                    lo - want
                } else {
                    want.saturating_sub(hi)
                }
            }
        }
    }
}

#[derive(Debug)]
struct Theme {
    /// Directories holding this theme (user's first).
    bases: Vec<PathBuf>,
    dirs: Vec<Dir>,
    inherits: Vec<String>,
}

impl Theme {
    fn load(name: &str, roots: &[PathBuf]) -> Option<Self> {
        let bases: Vec<PathBuf> = roots
            .iter()
            .map(|r| r.join(name))
            .filter(|p| p.is_dir())
            .collect();
        let index = bases
            .iter()
            .find_map(|b| std::fs::read_to_string(b.join("index.theme")).ok())?;
        let file = KeyFile::parse(&index);
        let main = file.group("Icon Theme")?;
        let list = |key: &str| -> Vec<String> {
            main.get(key)
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        };
        let mut names = list("Directories");
        for d in list("ScaledDirectories") {
            if !names.contains(&d) {
                names.push(d);
            }
        }
        let dirs = names
            .into_iter()
            .filter_map(|path| {
                let g = file.group(&path)?;
                let num = |k: &str| g.get(k).and_then(|v| v.parse::<u32>().ok());
                let size = num("Size")?;
                let kind = match g.get("Type") {
                    Some("Fixed") => Kind::Fixed,
                    Some("Scalable") => Kind::Scalable,
                    _ => Kind::Threshold,
                };
                Some(Dir {
                    size,
                    scale: num("Scale").unwrap_or(1).max(1),
                    kind,
                    min: num("MinSize").unwrap_or(size),
                    max: num("MaxSize").unwrap_or(size),
                    threshold: num("Threshold").unwrap_or(2),
                    path,
                })
            })
            .collect();
        Some(Self {
            bases,
            dirs,
            inherits: list("Inherits"),
        })
    }

    fn file(&self, dir: &Dir, name: &str) -> Option<PathBuf> {
        self.bases.iter().find_map(|base| {
            EXTENSIONS.iter().find_map(|ext| {
                let p = base.join(&dir.path).join(format!("{name}.{ext}"));
                p.is_file().then_some(p)
            })
        })
    }

    fn lookup(&self, name: &str, size: u32, scale: u32) -> Option<PathBuf> {
        if let Some(p) = self
            .dirs
            .iter()
            .filter(|d| d.matches(size, scale))
            .find_map(|d| self.file(d, name))
        {
            return Some(p);
        }
        // The closest size in device pixels (as the spec's DirectorySizeDistance): an icon
        // drawn for 96 px (breeze's apps/48, scalable to 256) beats one drawn at 22@2x, a
        // small monochrome glyph, when 48 px are wanted at scale 2. On a tie the asked
        // scale, then the larger directory: scaling down looks better than up.
        type Rank = (u32, bool, std::cmp::Reverse<u32>);
        let mut best: Option<(Rank, PathBuf)> = None;
        for d in &self.dirs {
            let rank = (
                d.distance(size, scale),
                d.scale != scale,
                std::cmp::Reverse(d.size * d.scale),
            );
            if best.as_ref().is_some_and(|(b, _)| *b <= rank) {
                continue;
            }
            if let Some(p) = self.file(d, name) {
                best = Some((rank, p));
            }
        }
        if best.is_some() {
            return best.map(|(_, p)| p);
        }
        None
    }
}

/// The user's icon theme with the themes it inherits; lookups are cached.
pub struct Icons {
    chain: Vec<Theme>,
    pixmaps: Vec<PathBuf>,
    cache: HashMap<(String, u32, u32), Option<PathBuf>>,
}

impl Icons {
    /// The theme named in the desktop's settings (GTK, KDE), else Adwaita / breeze.
    pub fn new() -> Self {
        Self::with_theme(&current_theme())
    }

    pub fn with_theme(name: &str) -> Self {
        let roots: Vec<PathBuf> = dirs::home_icons()
            .into_iter()
            .chain(dirs::all_data_dirs().into_iter().map(|d| d.join("icons")))
            .collect();
        let mut chain: Vec<Theme> = Vec::new();
        let mut queue: Vec<String> = vec![name.to_string()];
        let mut seen: Vec<String> = Vec::new();
        while let Some(n) = (!queue.is_empty()).then(|| queue.remove(0)) {
            if seen.contains(&n) {
                continue;
            }
            seen.push(n.clone());
            if let Some(theme) = Theme::load(&n, &roots) {
                queue.extend(theme.inherits.iter().cloned());
                chain.push(theme);
            }
            if queue.is_empty() && !seen.iter().any(|s| s == "hicolor") {
                queue.push("hicolor".into());
            }
        }
        if chain.is_empty() {
            log::warn!("no icon theme found (looked for \"{name}\" and hicolor)");
        }
        Self {
            chain,
            pixmaps: dirs::data_dirs().into_iter().map(|d| d.join("pixmaps")).collect(),
            cache: HashMap::new(),
        }
    }

    /// The file of icon `name` (an absolute path is taken as it is) closest to `size`
    /// logical pixels at integer `scale`.
    pub fn lookup(&mut self, name: &str, size: u32, scale: u32) -> Option<PathBuf> {
        if name.starts_with('/') {
            return Path::new(name).is_file().then(|| PathBuf::from(name));
        }
        // `Icon=myapp.png` (older entries): the theme lookup adds the extension itself.
        let name = [".png", ".svg", ".xpm"]
            .iter()
            .find_map(|ext| name.strip_suffix(ext))
            .unwrap_or(name);
        let key = (name.to_string(), size, scale);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        let found = self
            .chain
            .iter()
            .find_map(|t| t.lookup(name, size, scale))
            .or_else(|| {
                self.pixmaps.iter().find_map(|dir| {
                    EXTENSIONS.iter().find_map(|ext| {
                        let p = dir.join(format!("{name}.{ext}"));
                        p.is_file().then_some(p)
                    })
                })
            });
        self.cache.insert(key, found.clone());
        found
    }

    /// `name`, else its `-symbolic` form: some themes (Adwaita) have only that for status
    /// icons such as `weather-overcast`.
    pub fn lookup_or_symbolic(&mut self, name: &str, size: u32, scale: u32) -> Option<PathBuf> {
        self.lookup(name, size, scale).or_else(|| {
            if name.ends_with("-symbolic") {
                None
            } else {
                self.lookup(&format!("{name}-symbolic"), size, scale)
            }
        })
    }

    /// The first of `names` found; each name also tried without its last `-part`s
    /// (`image-jpeg` → `image`), as the spec suggests.
    pub fn lookup_any(&mut self, names: &[&str], size: u32, scale: u32) -> Option<PathBuf> {
        for name in names {
            if let Some(p) = self.lookup(name, size, scale) {
                return Some(p);
            }
        }
        for name in names {
            let mut n = *name;
            while let Some((head, _)) = n.rsplit_once('-') {
                if let Some(p) = self.lookup(head, size, scale) {
                    return Some(p);
                }
                n = head;
            }
        }
        None
    }

    /// Whether any theme was found.
    pub fn is_empty(&self) -> bool {
        self.chain.is_empty()
    }
}

impl Default for Icons {
    fn default() -> Self {
        Self::new()
    }
}

/// The icon theme of the desktop: `gtk-icon-theme-name` (GTK 3/4 settings), KDE's
/// `[Icons] Theme`, else Adwaita when installed, else breeze, else hicolor.
pub fn current_theme() -> String {
    let config = dirs::config_home();
    let from = |file: &str, group: &str, key: &str| -> Option<String> {
        let text = std::fs::read_to_string(config.as_ref()?.join(file)).ok()?;
        let f = KeyFile::parse(&text);
        f.group(group)?
            .get(key)
            .map(String::from)
            .filter(|v| !v.is_empty())
    };
    from("gtk-3.0/settings.ini", "Settings", "gtk-icon-theme-name")
        .or_else(|| from("gtk-4.0/settings.ini", "Settings", "gtk-icon-theme-name"))
        .or_else(|| from("kdeglobals", "Icons", "Theme"))
        .unwrap_or_else(|| {
            let installed = |n: &str| dirs::data_dirs().iter().any(|d| d.join("icons").join(n).is_dir());
            ["Adwaita", "breeze", "hicolor"]
                .into_iter()
                .find(|n| installed(n))
                .unwrap_or("hicolor")
                .to_string()
        })
}

/// Render the icon file at `path` to fit a `px`×`px` square (centred, aspect kept).
pub fn render(path: &Path, px: u32) -> Option<Pixmap> {
    let px = px.max(1);
    let is_svg = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
    if is_svg {
        render_svg(path, px)
    } else {
        render_raster(path, px)
    }
}

fn render_svg(path: &Path, px: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    render_svg_data(&data, px).or_else(|| {
        log::debug!("{}: not a usable SVG", path.display());
        None
    })
}

/// Render SVG text (e.g. an icon built into the program) to a `px`×`px` square.
pub fn render_svg_data(data: &[u8], px: u32) -> Option<Pixmap> {
    let px = px.max(1);
    let tree = resvg::usvg::Tree::from_data(
        data,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .map_err(|e| log::debug!("SVG: {e}"))
    .ok()?;
    let size = tree.size();
    let s = (px as f32 / size.width()).min(px as f32 / size.height());
    let (dx, dy) = (
        (px as f32 - size.width() * s) / 2.0,
        (px as f32 - size.height() * s) / 2.0,
    );
    let mut pixmap = Pixmap::new(px, px)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(s, s).post_translate(dx, dy),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

fn render_raster(path: &Path, px: u32) -> Option<Pixmap> {
    let img = image::open(path)
        .map_err(|e| log::debug!("{}: {e}", path.display()))
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let s = (px as f32 / w as f32).min(px as f32 / h as f32);
    let (nw, nh) = (
        ((w as f32 * s).round() as u32).max(1),
        ((h as f32 * s).round() as u32).max(1),
    );
    let img = if (nw, nh) == (w, h) {
        img
    } else {
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    };
    let mut pixmap = Pixmap::new(px, px)?;
    let (ox, oy) = ((px - nw) / 2, (px - nh) / 2);
    let data = pixmap.data_mut();
    for (y, row) in img.rows().enumerate() {
        for (x, p) in row.enumerate() {
            let [r, g, b, a] = p.0;
            let pre = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            let i = (((oy + y as u32) * px + ox + x as u32) * 4) as usize;
            data[i..i + 4].copy_from_slice(&[pre(r), pre(g), pre(b), a]);
        }
    }
    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(kind: Kind, size: u32, min: u32, max: u32) -> Dir {
        Dir {
            path: String::new(),
            size,
            scale: 1,
            kind,
            min,
            max,
            threshold: 2,
        }
    }

    #[test]
    fn directory_size_rules() {
        let fixed = dir(Kind::Fixed, 48, 48, 48);
        assert!(fixed.matches(48, 1) && !fixed.matches(47, 1) && !fixed.matches(48, 2));
        assert_eq!(fixed.distance(64, 1), 16);
        let scalable = dir(Kind::Scalable, 48, 16, 256);
        assert!(scalable.matches(100, 1));
        assert_eq!(scalable.distance(8, 1), 8);
        let threshold = dir(Kind::Threshold, 48, 48, 48);
        assert!(threshold.matches(50, 1) && !threshold.matches(51, 1));
        assert_eq!(threshold.distance(60, 1), 10);
    }

    #[test]
    fn a_theme_from_files() {
        let root = std::env::temp_dir().join(format!("jantar-icons-{}", std::process::id()));
        let theme = root.join("test-theme");
        std::fs::create_dir_all(theme.join("48x48/places")).expect("dir");
        std::fs::create_dir_all(theme.join("scalable/places")).expect("dir");
        std::fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nName=T\nDirectories=48x48/places,scalable/places\n\n[48x48/places]\nSize=48\nType=Fixed\n\n[scalable/places]\nSize=64\nMinSize=8\nMaxSize=512\nType=Scalable\n",
        )
        .expect("index");
        std::fs::write(theme.join("48x48/places/folder.png"), b"").expect("png");
        std::fs::write(theme.join("scalable/places/folder.svg"), b"").expect("svg");
        std::fs::write(theme.join("scalable/places/trash.svg"), b"").expect("svg");
        let t = Theme::load("test-theme", std::slice::from_ref(&root)).expect("theme");
        assert_eq!(t.dirs.len(), 2);
        let found = |name: &str, size| {
            t.lookup(name, size, 1)
                .map(|p| p.strip_prefix(&theme).expect("in theme").to_path_buf())
        };
        assert_eq!(found("folder", 48), Some("48x48/places/folder.png".into()));
        assert_eq!(found("folder", 96), Some("scalable/places/folder.svg".into()));
        assert_eq!(found("trash", 48), Some("scalable/places/trash.svg".into()));
        assert_eq!(found("missing", 48), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_big_icon_beats_a_small_one_of_the_asked_scale() {
        // As in breeze: apps/22@2x holds small monochrome glyphs, apps/48 the coloured
        // icons (scalable up to 256); 48 px at scale 2 is 96 device pixels.
        let root = std::env::temp_dir().join(format!("jantar-icons-scale-{}", std::process::id()));
        let theme = root.join("test-theme");
        std::fs::create_dir_all(theme.join("apps/22@2x")).expect("dir");
        std::fs::create_dir_all(theme.join("apps/48")).expect("dir");
        std::fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nName=T\nDirectories=apps/22@2x,apps/48\n\n[apps/22@2x]\nSize=22\nScale=2\nType=Fixed\n\n[apps/48]\nSize=48\nMinSize=48\nMaxSize=256\nType=Scalable\n",
        )
        .expect("index");
        std::fs::write(theme.join("apps/22@2x/terminal.svg"), b"").expect("svg");
        std::fs::write(theme.join("apps/48/terminal.svg"), b"").expect("svg");
        let t = Theme::load("test-theme", std::slice::from_ref(&root)).expect("theme");
        let found = |size, scale| {
            t.lookup("terminal", size, scale)
                .map(|p| p.strip_prefix(&theme).expect("in theme").to_path_buf())
        };
        assert_eq!(found(48, 2), Some("apps/48/terminal.svg".into()));
        assert_eq!(found(22, 2), Some("apps/22@2x/terminal.svg".into()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
