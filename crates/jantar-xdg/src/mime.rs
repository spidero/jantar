//! File types from the shared MIME database (`mime/globs2`, `mime/icons`,
//! `mime/generic-icons`): by file name only, no content sniffing.

use std::collections::HashMap;
use std::path::Path;

use crate::dirs;

pub struct MimeDb {
    /// `*.ext` patterns (lower case, without `*.`): (weight, type).
    extensions: HashMap<String, (u32, String)>,
    /// Whole file names (`Makefile`).
    names: HashMap<String, String>,
    icons: HashMap<String, String>,
    generic: HashMap<String, String>,
}

impl MimeDb {
    /// Read the database from `$XDG_DATA_HOME` and `$XDG_DATA_DIRS` (`mime/`).
    pub fn load() -> Self {
        let mut db = Self::empty();
        // Lower priority first: later files override.
        for dir in dirs::all_data_dirs().iter().rev() {
            let mime = dir.join("mime");
            if let Ok(text) = std::fs::read_to_string(mime.join("globs2")) {
                db.add_globs(&text);
            }
            for (file, map) in [("icons", &mut db.icons), ("generic-icons", &mut db.generic)] {
                if let Ok(text) = std::fs::read_to_string(mime.join(file)) {
                    add_pairs(map, &text);
                }
            }
        }
        db
    }

    fn empty() -> Self {
        Self {
            extensions: HashMap::new(),
            names: HashMap::new(),
            icons: HashMap::new(),
            generic: HashMap::new(),
        }
    }

    fn add_globs(&mut self, text: &str) {
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.split(':');
            let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let weight: u32 = weight.parse().unwrap_or(50);
            if let Some(ext) = glob.strip_prefix("*.")
                && !ext.contains(['*', '?', '['])
            {
                let ext = ext.to_lowercase();
                if self.extensions.get(&ext).is_none_or(|(w, _)| weight > *w) {
                    self.extensions.insert(ext, (weight, mime.to_string()));
                }
            } else if !glob.contains(['*', '?', '[']) {
                self.names.insert(glob.to_string(), mime.to_string());
            }
        }
    }

    /// The type of a file by its name (`report.tar.gz` → `application/x-compressed-tar`).
    pub fn for_name(&self, name: &str) -> Option<&str> {
        if let Some(m) = self.names.get(name) {
            return Some(m);
        }
        let lower = name.to_lowercase();
        // The longest extension first: "tar.gz" before "gz".
        lower
            .match_indices('.')
            .map(|(i, _)| &lower[i + 1..])
            .find_map(|ext| self.extensions.get(ext))
            .map(|(_, m)| m.as_str())
    }

    /// Icon names for a file at `path`, best first (folders get `folder`).
    pub fn icon_names(&self, path: &Path) -> Vec<String> {
        if path.is_dir() {
            return vec!["folder".into()];
        }
        let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        let mime = self.for_name(&name).unwrap_or("application/octet-stream");
        self.icons_for(mime)
    }

    /// Icon names for a MIME type, best first.
    pub fn icons_for(&self, mime: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        out.extend(self.icons.get(mime).cloned());
        out.push(mime.replace('/', "-"));
        let major = mime.split('/').next().unwrap_or("application");
        out.push(
            self.generic
                .get(mime)
                .cloned()
                .unwrap_or_else(|| format!("{major}-x-generic")),
        );
        out.push("text-x-generic".into());
        out.dedup();
        out
    }
}

fn add_pairs(map: &mut HashMap<String, String>, text: &str) {
    for line in text.lines() {
        if let Some((mime, icon)) = line.split_once(':') {
            map.insert(mime.to_string(), icon.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_and_icons_by_name() {
        let mut db = MimeDb::empty();
        db.add_globs(
            "# c\n50:application/pdf:*.pdf\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n10:text/x-makefile:Makefile\n50:image/jpeg:*.jpg\n",
        );
        add_pairs(&mut db.generic, "image/jpeg:image-x-generic\n");
        assert_eq!(db.for_name("x.PDF"), Some("application/pdf"));
        assert_eq!(db.for_name("a.b.tar.gz"), Some("application/x-compressed-tar"));
        assert_eq!(db.for_name("x.gz"), Some("application/gzip"));
        assert_eq!(db.for_name("Makefile"), Some("text/x-makefile"));
        assert_eq!(db.for_name("noext"), None);
        assert_eq!(
            db.icons_for("image/jpeg"),
            vec!["image-jpeg", "image-x-generic", "text-x-generic"]
        );
    }
}
