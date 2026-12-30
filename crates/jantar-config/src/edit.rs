//! Editing `jantar.toml` in place: values change, comments and layout stay.
//!
//! Every change is validated by parsing the edited text with jantar-config (the same
//! rules the shell uses) before it is written, so the file never holds a configuration
//! the shell would reject. Writes are atomic (temporary file + rename in the same
//! directory); a symlinked `jantar.toml` keeps its link and the target is replaced.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{Config, DisplayLayout, Profile};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, Value, value};

#[derive(Clone)]
pub struct ConfigDoc {
    path: PathBuf,
    doc: DocumentMut,
    /// The file text as last read or written, to notice edits made elsewhere.
    on_disk: Option<String>,
}

impl ConfigDoc {
    /// Read `path`; a missing file starts as an empty document with `version = 1`.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Self::from_text(path, &format!("version = {}\n", crate::SCHEMA_VERSION));
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut doc = Self::from_text(path, &text)?;
        doc.on_disk = Some(text);
        Ok(doc)
    }

    pub fn from_text(path: &Path, text: &str) -> Result<Self, String> {
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            doc,
            on_disk: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The configuration this document describes (defaults for missing keys).
    pub fn config(&self) -> Result<Config, String> {
        crate::parse(&self.text())
            .map(|l| l.config)
            .map_err(|e| e.to_string())
    }

    /// Set `keys` (e.g. `["wallpaper", "slideshow", "interval"]`) to `value`, creating
    /// missing tables. Keeps the value's existing comment/whitespace decoration.
    pub fn set(&mut self, keys: &[&str], value: impl Into<Value>) {
        let Some((last, tables)) = keys.split_last() else {
            return;
        };
        let mut table: &mut Table = self.doc.as_table_mut();
        for key in tables {
            let item = table.entry(key).or_insert_with(|| {
                let mut t = Table::new();
                // [a.b] alone, without an empty [a] header above it.
                t.set_implicit(true);
                Item::Table(t)
            });
            if !item.is_table() {
                // A dotted or inline table: turn it into a normal one, keeping its entries.
                let converted = std::mem::take(item).into_table().unwrap_or_default();
                *item = Item::Table(converted);
            }
            let Some(t) = item.as_table_mut() else { return };
            table = t;
        }
        let mut value = value.into();
        if let Some(old) = table.get(last).and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        table.insert(last, Item::Value(value));
    }

    /// Remove `keys` (nothing happens when it is not there).
    pub fn remove(&mut self, keys: &[&str]) {
        let Some((last, tables)) = keys.split_last() else {
            return;
        };
        // Inline tables too.
        let mut table: &mut dyn TableLike = self.doc.as_table_mut();
        for key in tables {
            let Some(t) = table.get_mut(key).and_then(Item::as_table_like_mut) else {
                return;
            };
            table = t;
        }
        table.remove(last);
    }

    /// Write the user's own terminal scheme `[term.schemes.<id>]` (replacing one with
    /// that id), or remove it with `None`.
    pub fn set_term_scheme(&mut self, id: &str, scheme: Option<&crate::TermScheme>) {
        let Some(scheme) = scheme else {
            self.remove(&["term", "schemes", id]);
            // No empty [term.schemes] left behind.
            let empty = self
                .doc
                .get("term")
                .and_then(|t| t.get("schemes"))
                .and_then(Item::as_table)
                .is_some_and(Table::is_empty);
            if empty {
                self.remove(&["term", "schemes"]);
            }
            return;
        };
        let mut t = Table::new();
        t.insert("name", value(scheme.name.as_str()));
        t.insert("foreground", value(scheme.foreground.to_string()));
        t.insert("background", value(scheme.background.to_string()));
        if let Some(c) = scheme.cursor {
            t.insert("cursor", value(c.to_string()));
        }
        let mut palette: Array = scheme.palette.iter().map(|c| c.to_string()).collect();
        // Eight colors a line: the normal and the bright ones.
        for (i, v) in palette.iter_mut().enumerate() {
            v.decor_mut().set_prefix(if i % 8 == 0 { "\n    " } else { " " });
        }
        palette.set_trailing("\n");
        palette.set_trailing_comma(true);
        t.insert("palette", value(palette));
        if let Some(c) = scheme.border {
            t.insert("border", value(c.to_string()));
        }
        if scheme.scanlines {
            t.insert("scanlines", value(true));
        }
        // Into [term] (made a normal table, as `set` does), then its implicit `schemes`.
        self.set(&["term", "schemes", id, "name"], scheme.name.as_str());
        let Some(schemes) = self
            .doc
            .get_mut("term")
            .and_then(|t| t.get_mut("schemes"))
            .and_then(Item::as_table_mut)
        else {
            return;
        };
        schemes.set_implicit(true);
        schemes.insert(id, Item::Table(t));
    }

    /// Set `keys` to a list of strings.
    pub fn set_strings(&mut self, keys: &[&str], items: &[String]) {
        let array: Array = items.iter().map(String::as_str).collect();
        self.set(keys, array);
    }

    /// Replace the `[[profile]]` entries (saved monitor layouts per set of monitors) and
    /// the loose `[[display]]` list of older files (removed when empty).
    pub fn set_layouts(&mut self, profiles: &[Profile], loose: &[DisplayLayout]) {
        let mut tables = ArrayOfTables::new();
        for p in profiles {
            let mut t = Table::new();
            if !p.name.is_empty() {
                t.insert("name", value(p.name.as_str()));
            }
            let displays: ArrayOfTables = p.displays.iter().map(display_table).collect();
            t.insert("display", Item::ArrayOfTables(displays));
            tables.push(t);
        }
        if loose.is_empty() {
            self.doc.remove("display");
        } else {
            let loose: ArrayOfTables = loose.iter().map(display_table).collect();
            self.doc.insert("display", Item::ArrayOfTables(loose));
        }
        if tables.is_empty() {
            self.doc.remove("profile");
        } else {
            self.doc.insert("profile", Item::ArrayOfTables(tables));
        }
    }

    /// Replace the `[[desktop.tiles]]` entries (removed when empty).
    pub fn set_tiles(&mut self, tiles: &[crate::Tile]) {
        let tables: ArrayOfTables = tiles
            .iter()
            .map(|t| {
                let mut table = Table::new();
                table.insert("plugin", value(t.plugin.as_str()));
                if let Some(id) = t.id.as_deref().filter(|i| !i.is_empty()) {
                    table.insert("id", value(id));
                }
                if let Some(o) = t.output.as_deref().filter(|o| !o.is_empty()) {
                    table.insert("output", value(o));
                }
                table.insert("x", value(i64::from(t.x)));
                table.insert("y", value(i64::from(t.y)));
                table.insert("size", value(t.size.name()));
                table
            })
            .collect();
        let desktop = self.doc.entry("desktop").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let Some(desktop) = desktop.as_table_like_mut() else {
            return;
        };
        if tables.is_empty() {
            desktop.remove("tiles");
        } else {
            desktop.insert("tiles", Item::ArrayOfTables(tables));
        }
    }

    /// Replace `[[screensaver.panels]]`; none is written as `panels = []` (no key would
    /// mean the default panels).
    pub fn set_saver_panels(&mut self, panels: &[crate::SaverPanel]) {
        // Two decimals: a pixel or so on any screen.
        let frac = |f: crate::Fraction| (f64::from(f.get()) * 1000.0).round() / 1000.0;
        let tables: ArrayOfTables = panels
            .iter()
            .map(|p| {
                let mut table = Table::new();
                table.insert("panel", value(p.panel.as_str()));
                table.insert("x", value(frac(p.x)));
                table.insert("y", value(frac(p.y)));
                table.insert("size", value(p.size.name()));
                table
            })
            .collect();
        let saver = self.doc.entry("screensaver").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let Some(saver) = saver.as_table_like_mut() else {
            return;
        };
        if tables.is_empty() {
            saver.insert("panels", value(Array::new()));
        } else {
            saver.insert("panels", Item::ArrayOfTables(tables));
        }
    }

    /// Replace the `[[keys.custom]]` entries (removed when empty).
    pub fn set_custom_keys(&mut self, keys: &[crate::CustomKey]) {
        let tables: ArrayOfTables = keys
            .iter()
            .map(|k| {
                let mut table = Table::new();
                table.insert("key", value(k.key.as_str()));
                table.insert("command", value(k.command.as_str()));
                if !k.name.is_empty() {
                    table.insert("name", value(k.name.as_str()));
                }
                table
            })
            .collect();
        let section = self.doc.entry("keys").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let Some(section) = section.as_table_like_mut() else {
            return;
        };
        if tables.is_empty() {
            section.remove("custom");
        } else {
            section.insert("custom", Item::ArrayOfTables(tables));
        }
    }

    /// Apply `edit`, keep it only if the result is a valid configuration, and write the
    /// file. On error the document is unchanged and nothing is written.
    ///
    /// If the file was changed by someone else since it was read (an editor, the shell's
    /// future panel edit mode), that version is taken first, so their edit is not lost.
    pub fn change(&mut self, edit: impl FnOnce(&mut Self)) -> Result<Config, String> {
        self.take_external_edit();
        let before = self.doc.clone();
        edit(self);
        let text = self.text();
        let result = crate::parse(&text)
            .map(|l| l.config)
            .map_err(|e| e.to_string())
            .and_then(|config| self.save(text).map(|()| config));
        if result.is_err() {
            self.doc = before;
        }
        result
    }

    /// Put a whole other file text in place (a restored copy): written only if it is a valid
    /// configuration.
    pub fn replace(&mut self, text: &str) -> Result<Config, String> {
        let config = crate::parse(text).map_err(|e| e.to_string())?.config;
        let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
        // What is on disk now, so that `save` compares with the real file.
        self.on_disk = std::fs::read_to_string(&self.path).ok();
        self.save(doc.to_string())?;
        self.doc = doc;
        Ok(config)
    }

    fn take_external_edit(&mut self) {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return;
        };
        if self.on_disk.as_deref() == Some(text.as_str()) {
            return;
        }
        // Text that no longer parses as TOML cannot be merged: our copy is kept and
        // written over it.
        if let Ok(doc) = text.parse::<DocumentMut>() {
            self.doc = doc;
        }
        self.on_disk = Some(text);
    }

    /// Write `text` (the document's text) unless the file already holds exactly that.
    fn save(&mut self, text: String) -> Result<(), String> {
        if self.on_disk.as_deref() == Some(text.as_str()) {
            return Ok(());
        }
        // Write next to the real file, so a symlinked jantar.toml stays a symlink.
        let target = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let dir = target.parent().ok_or("configuration path has no directory")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "jantar.toml".into());
        let tmp = dir.join(format!(".{name}.tmp{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            // Keep the file's mode (e.g. 0600) instead of the default for new files.
            if let Ok(meta) = std::fs::metadata(&target) {
                f.set_permissions(meta.permissions())?;
            }
            f.sync_all()?;
            std::fs::rename(&tmp, &target)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot write {}: {e}", target.display())
        })?;
        self.on_disk = Some(text);
        Ok(())
    }
}

/// One `[[…display]]` entry; values that mean "as it is" are left out.
fn display_table(l: &DisplayLayout) -> Table {
    let mut t = Table::new();
    for (key, v) in [
        ("make", &l.make),
        ("model", &l.model),
        ("serial", &l.serial),
        ("name", &l.name),
    ] {
        if !v.is_empty() {
            t.insert(key, value(v.as_str()));
        }
    }
    let position: Array = l.position.iter().map(|&v| i64::from(v)).collect();
    t.insert("position", value(position));
    if !l.enabled {
        t.insert("enabled", value(false));
    }
    if !l.mode.is_empty() {
        t.insert("mode", value(l.mode.as_str()));
    }
    if l.scale > 0.0 {
        t.insert("scale", value(l.scale));
    }
    if l.rotation != 0 {
        t.insert("rotation", value(i64::from(l.rotation)));
    }
    if l.primary {
        t.insert("primary", value(true));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WallpaperMode;

    const TEXT: &str = "\
# My desktop
version = 1

[wallpaper]
mode = \"single\"   # or slideshow
image = \"~/a.jpg\"
";

    fn doc(text: &str) -> ConfigDoc {
        ConfigDoc::from_text(Path::new("/nonexistent/jantar.toml"), text).expect("parses")
    }

    #[test]
    fn saver_panels_round_trip() {
        let mut d = ConfigDoc::from_text(Path::new("j.toml"), "[screensaver]\ndim = 0.5\n").expect("doc");
        let panels = vec![
            crate::SaverPanel {
                panel: "calendar".into(),
                x: crate::Fraction::new_unchecked(0.25),
                y: crate::Fraction::new_unchecked(0.75),
                size: crate::TileSize::Small,
            },
            crate::SaverPanel {
                panel: "weather".into(),
                x: crate::Fraction::new_unchecked(0.123_456),
                y: crate::Fraction::new_unchecked(1.0),
                size: crate::TileSize::Large,
            },
        ];
        d.set_saver_panels(&panels);
        let c = d.config().expect("valid");
        assert_eq!(c.screensaver.panels.len(), 2);
        assert_eq!(c.screensaver.panels[0], panels[0]);
        assert!((c.screensaver.panels[1].x.get() - 0.123).abs() < 1e-6);
        assert!((c.screensaver.dim.get() - 0.5).abs() < 1e-6);
        // None at all stays none (not the default panels).
        d.set_saver_panels(&[]);
        assert!(d.config().expect("valid").screensaver.panels.is_empty());
        d.set_saver_panels(&panels[..1]);
        assert_eq!(d.config().expect("valid").screensaver.panels, panels[..1]);
    }

    #[test]
    fn tiles_round_trip() {
        use crate::{Tile, TileSize};
        let mut d = doc(TEXT);
        let tiles = vec![
            Tile {
                plugin: "cpu".into(),
                id: None,
                output: None,
                x: 40,
                y: 60,
                size: TileSize::Large,
            },
            Tile {
                plugin: "notes".into(),
                id: Some("n1".into()),
                output: None,
                x: 0,
                y: 0,
                size: TileSize::Medium,
            },
        ];
        d.set_tiles(&tiles);
        assert_eq!(d.config().expect("valid").desktop.tiles, tiles);
        d.set_tiles(&[]);
        let t = d.text();
        assert!(!t.contains("tiles") && !t.contains("[desktop]"), "{t}");
        assert!(d.config().expect("valid").desktop.tiles.is_empty());
    }

    #[test]
    fn set_keeps_comments_and_decoration() {
        let mut d = doc(TEXT);
        d.set(&["wallpaper", "mode"], "slideshow");
        let t = d.text();
        assert!(t.starts_with("# My desktop\n"), "{t}");
        assert!(t.contains("mode = \"slideshow\"   # or slideshow"), "{t}");
        assert_eq!(
            d.config().expect("valid").wallpaper.mode,
            WallpaperMode::Slideshow
        );
    }

    #[test]
    fn set_creates_nested_tables_without_empty_headers() {
        let mut d = doc("version = 1\n");
        d.set(&["wallpaper", "slideshow", "interval"], "5m");
        let t = d.text();
        assert!(t.contains("[wallpaper.slideshow]\ninterval = \"5m\""), "{t}");
        assert!(!t.contains("[wallpaper]\n"), "{t}");
        let cfg = d.config().expect("valid");
        assert_eq!(cfg.wallpaper.slideshow.interval.0.as_secs(), 300);
    }

    #[test]
    fn set_converts_dotted_tables() {
        let mut d = doc("version = 1\nwallpaper.mode = \"single\"\n");
        d.set(&["wallpaper", "fit"], "tile");
        let cfg = d.config().expect("valid");
        assert_eq!(cfg.wallpaper.fit, crate::Fit::Tile);
    }

    #[test]
    fn invalid_change_is_rolled_back_and_not_written() {
        let mut d = doc(TEXT);
        let err = d.change(|d| d.set(&["wallpaper", "mode"], "sometimes"));
        assert!(err.is_err());
        assert!(d.text().contains("mode = \"single\""));
    }

    #[test]
    fn change_writes_atomically_through_a_symlink() {
        let dir = std::env::temp_dir().join(format!("jantar-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).expect("mkdir");
        let real = dir.join("real/jantar.toml");
        std::fs::write(&real, TEXT).expect("write");
        let link = dir.join("jantar.toml");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");

        let mut d = ConfigDoc::load(&link).expect("load");
        d.change(|d| d.set(&["wallpaper", "fit"], "center"))
            .expect("valid");
        assert!(link.symlink_metadata().expect("meta").file_type().is_symlink());
        let written = std::fs::read_to_string(&real).expect("read");
        assert!(written.contains("fit = \"center\"") && written.contains("# My desktop"));
        let leftovers = std::fs::read_dir(dir.join("real")).expect("ls").count();
        assert_eq!(leftovers, 1, "temporary file left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edits_made_elsewhere_are_kept() {
        let dir = std::env::temp_dir().join(format!("jantar-settings-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("jantar.toml");
        std::fs::write(&path, TEXT).expect("write");
        let mut d = ConfigDoc::load(&path).expect("load");
        // An editor changes another key while the window is open.
        std::fs::write(&path, TEXT.replace("[wallpaper]", "[wallpaper]\nfit = \"tile\"")).expect("write");
        d.change(|d| d.set(&["wallpaper", "mode"], "slideshow"))
            .expect("valid");
        let written = std::fs::read_to_string(&path).expect("read");
        assert!(
            written.contains("fit = \"tile\"") && written.contains("mode = \"slideshow\""),
            "{written}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_document_is_not_rewritten() {
        let dir = std::env::temp_dir().join(format!("jantar-settings-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("jantar.toml");
        std::fs::write(&path, TEXT).expect("write");
        let mut d = ConfigDoc::load(&path).expect("load");
        let before = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("mtime");
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.change(|d| d.set(&["wallpaper", "mode"], "single"))
            .expect("valid");
        let after = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("mtime");
        assert_eq!(before, after, "same text was written again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profiles_are_written_as_nested_arrays_of_tables() {
        let mut d = doc(&format!("{TEXT}\n[[display]]\nname = \"OLD\"\n"));
        let profiles = [Profile {
            name: "BenQ G2420HD + HDMI-A-1".into(),
            displays: vec![
                DisplayLayout {
                    make: "BNQ".into(),
                    model: "BenQ G2420HD".into(),
                    serial: "X1".into(),
                    position: [1920, 0],
                    primary: true,
                    ..DisplayLayout::default()
                },
                DisplayLayout {
                    name: "HDMI-A-1".into(),
                    position: [0, 0],
                    ..DisplayLayout::default()
                },
            ],
        }];
        d.set_layouts(&profiles, &[]);
        let t = d.text();
        assert!(t.starts_with("# My desktop\n"), "{t}");
        assert!(t.contains("[[profile.display]]\nmake = \"BNQ\""), "{t}");
        assert!(t.contains("primary = true"), "{t}");
        assert!(!t.contains("OLD"), "an empty loose list goes: {t}");
        let c = d.config().expect("valid");
        assert_eq!(c.profiles, profiles.to_vec());
        assert!(c.displays.is_empty());
        d.set_layouts(&[], &[]);
        assert!(!d.text().contains("profile"));
    }

    #[test]
    fn missing_file_starts_with_the_schema_version() {
        let d = ConfigDoc::load(Path::new("/nonexistent/jantar.toml")).expect("load");
        assert_eq!(d.text(), "version = 1\n");
        assert!(d.config().is_ok());
    }

    #[test]
    fn amber_widths_with_dotted_keys() {
        let mut d = doc("[amber]\nsingle = false\n");
        d.set(&["amber", "widths", "size"], 12_i64);
        d.set(&["amber", "widths", "image-info.size"], 14_i64);
        let config = d.config().expect("valid");
        assert_eq!(config.amber.widths.get("size"), Some(&12));
        assert_eq!(config.amber.widths.get("image-info.size"), Some(&14));
        assert!(d.text().contains("\"image-info.size\" = 14"), "{}", d.text());
        d.remove(&["amber", "widths"]);
        assert!(d.config().expect("valid").amber.widths.is_empty());
    }
}
