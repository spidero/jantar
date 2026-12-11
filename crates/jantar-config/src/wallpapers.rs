//! Wallpaper sets: directories of images installed by packages (`jantar-wallpapers-<id>`)
//! in `$XDG_DATA_DIRS/jantar/wallpapers/<id>/`, or by the user in
//! `$XDG_DATA_HOME/jantar/wallpapers/<id>/`. Each holds the images and `set.toml`:
//!
//! ```toml
//! name = "Amber"
//! author = "Jantar"
//! license = "CC-BY-SA-4.0"
//! [names]
//! pl = "Bursztyn"
//! ```
//!
//! A set in the user's directory hides an installed set with the same id.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Lang, Slideshow, home_dir, pictures_dir, resolve_path, wallpaper_files};

/// The set shown when the configuration names none (installed by the `jantar` package's
/// recommended `jantar-wallpapers-amber`).
pub const DEFAULT_SET: &str = "amber";

/// Default slideshow directory name inside the XDG pictures directory.
pub const SLIDESHOW_SUBDIR: &str = "Tapety";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperSet {
    /// Directory name, written to `wallpaper.slideshow.set`.
    pub id: String,
    pub dir: PathBuf,
    /// English name; the id when `set.toml` is missing or has none.
    pub name: String,
    /// Translated names by language code ("pl").
    pub names: HashMap<String, String>,
    pub author: String,
    pub license: String,
}

impl WallpaperSet {
    /// The name in the interface language, else the English one.
    pub fn name(&self, lang: Lang) -> &str {
        let code = match lang {
            Lang::Pl => "pl",
            Lang::En => "en",
        };
        self.names.get(code).unwrap_or(&self.name)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SetFile {
    name: String,
    names: HashMap<String, String>,
    author: String,
    license: String,
}

/// `$XDG_DATA_HOME/jantar/wallpapers`, then the same under each of `$XDG_DATA_DIRS`.
pub fn wallpaper_set_dirs() -> Vec<PathBuf> {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(home_dir()?.join(".local/share")));
    let mut data_dirs: Vec<PathBuf> = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_default()
        .split(':')
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect();
    if data_dirs.is_empty() {
        data_dirs = vec!["/usr/local/share".into(), "/usr/share".into()];
    }
    data_home
        .into_iter()
        .chain(data_dirs)
        .map(|d| d.join("jantar/wallpapers"))
        .collect()
}

/// The installed sets that have images, sorted by id; the first directory wins for an id.
pub fn wallpaper_sets() -> Vec<WallpaperSet> {
    sets_in(&wallpaper_set_dirs())
}

fn sets_in(roots: &[PathBuf]) -> Vec<WallpaperSet> {
    let mut sets: Vec<WallpaperSet> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if id.starts_with('.') || sets.iter().any(|s| s.id == id) {
                continue;
            }
            let dir = entry.path();
            if !dir.is_dir() || wallpaper_files(&dir).is_empty() {
                continue;
            }
            sets.push(read_set(id, dir));
        }
    }
    sets.sort_by(|a, b| a.id.cmp(&b.id));
    sets
}

fn read_set(id: String, dir: PathBuf) -> WallpaperSet {
    let file = dir.join("set.toml");
    let meta = match std::fs::read_to_string(&file) {
        Ok(text) => toml::from_str::<SetFile>(&text).unwrap_or_else(|e| {
            log::warn!("{}: {}", file.display(), e.message());
            SetFile::default()
        }),
        Err(_) => SetFile::default(),
    };
    WallpaperSet {
        name: if meta.name.is_empty() {
            id.clone()
        } else {
            meta.name
        },
        id,
        dir,
        names: meta.names,
        author: meta.author,
        license: meta.license,
    }
}

/// Where the slideshow's images come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlideshowSource {
    /// `wallpaper.slideshow.dir`, or the pictures folder's `Tapety` when it has images.
    Dir(PathBuf),
    Set(WallpaperSet),
}

impl SlideshowSource {
    pub fn dir(&self) -> &Path {
        match self {
            SlideshowSource::Dir(d) => d,
            SlideshowSource::Set(s) => &s.dir,
        }
    }
}

/// The slideshow's directory for the configuration:
/// 1. `dir`, when set;
/// 2. the set named by `set`, when installed;
/// 3. `$XDG_PICTURES_DIR/Tapety`, when it has images;
/// 4. the default set, else the first installed one;
/// 5. `$XDG_PICTURES_DIR/Tapety` (empty: the plain color shows).
pub fn slideshow_source(cfg: &Slideshow, config_dir: &Path) -> Option<SlideshowSource> {
    slideshow_source_among(cfg, config_dir, &wallpaper_sets())
}

/// [`slideshow_source`] among sets already listed by [`wallpaper_sets`].
pub fn slideshow_source_among(
    cfg: &Slideshow,
    config_dir: &Path,
    sets: &[WallpaperSet],
) -> Option<SlideshowSource> {
    let tapety = pictures_dir().map(|d| d.join(SLIDESHOW_SUBDIR));
    choose_source(cfg, config_dir, tapety, sets)
}

fn choose_source(
    cfg: &Slideshow,
    config_dir: &Path,
    tapety: Option<PathBuf>,
    sets: &[WallpaperSet],
) -> Option<SlideshowSource> {
    if !cfg.dir.is_empty() {
        return resolve_path(&cfg.dir, config_dir).map(SlideshowSource::Dir);
    }
    let find = |id: &str| sets.iter().find(|s| s.id == id).cloned();
    if !cfg.set.is_empty() {
        match find(&cfg.set) {
            Some(set) => return Some(SlideshowSource::Set(set)),
            None => log::warn!("wallpaper set \"{}\" is not installed", cfg.set),
        }
    }
    if let Some(dir) = tapety.as_ref().filter(|d| !wallpaper_files(d).is_empty()) {
        return Some(SlideshowSource::Dir(dir.clone()));
    }
    find(DEFAULT_SET)
        .or_else(|| sets.first().cloned())
        .map(SlideshowSource::Set)
        .or_else(|| tapety.map(SlideshowSource::Dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jantar-sets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn set(root: &Path, id: &str, toml: Option<&str>, images: usize) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).expect("mkdir");
        for i in 0..images {
            std::fs::write(dir.join(format!("{i}.webp")), b"").expect("write");
        }
        if let Some(t) = toml {
            std::fs::write(dir.join("set.toml"), t).expect("write");
        }
    }

    #[test]
    fn sets_are_read_and_the_first_root_wins() {
        let a = tmp("a");
        let b = tmp("b");
        set(&a, "amber", Some("name = \"Amber (mine)\""), 1);
        set(
            &b,
            "amber",
            Some("name = \"Amber\"\n[names]\npl = \"Bursztyn\""),
            2,
        );
        set(
            &b,
            "baltic",
            Some(
                "name = \"Baltic\"\nauthor = \"Jantar\"\nlicense = \"CC-BY-SA-4.0\"\n[names]\npl = \"Bałtyk\"",
            ),
            1,
        );
        set(&b, "empty", None, 0);
        set(&b, "plain", None, 1);
        let sets = sets_in(&[a.clone(), b.clone()]);
        let ids: Vec<&str> = sets.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["amber", "baltic", "plain"]);
        assert_eq!(sets[0].name(Lang::Pl), "Amber (mine)");
        assert_eq!(sets[1].name(Lang::Pl), "Bałtyk");
        assert_eq!(sets[1].name(Lang::En), "Baltic");
        assert_eq!(sets[1].license, "CC-BY-SA-4.0");
        assert_eq!(sets[2].name(Lang::En), "plain");
        let _ = std::fs::remove_dir_all(a);
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn source_order() {
        let root = tmp("source");
        set(&root, "amber", None, 1);
        set(&root, "baltic", None, 1);
        let sets = sets_in(std::slice::from_ref(&root));
        let tapety = root.join("Tapety");
        let cfg_dir = Path::new("/cfg");
        let pick = |dir: &str, set: &str| {
            let cfg = Slideshow {
                dir: dir.into(),
                set: set.into(),
                ..Slideshow::default()
            };
            choose_source(&cfg, cfg_dir, Some(tapety.clone()), &sets).map(|s| s.dir().to_path_buf())
        };
        // dir wins over set.
        assert_eq!(pick("pics", "baltic"), Some(PathBuf::from("/cfg/pics")));
        assert_eq!(pick("", "baltic"), Some(root.join("baltic")));
        // Unknown set, no Tapety images: the default set.
        assert_eq!(pick("", "nope"), Some(root.join("amber")));
        assert_eq!(pick("", ""), Some(root.join("amber")));
        // Tapety with images comes before the default set, not before a named one.
        std::fs::create_dir_all(&tapety).expect("mkdir");
        std::fs::write(tapety.join("a.jpg"), b"").expect("write");
        assert_eq!(pick("", ""), Some(tapety.clone()));
        assert_eq!(pick("", "baltic"), Some(root.join("baltic")));
        // Nothing installed: Tapety even when empty.
        std::fs::remove_file(tapety.join("a.jpg")).expect("remove");
        let cfg = Slideshow::default();
        assert_eq!(
            choose_source(&cfg, cfg_dir, Some(tapety.clone()), &[]),
            Some(SlideshowSource::Dir(tapety))
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
