//! Renaming many entries at once (Ctrl+M): a pattern where `[N]` is the name without its
//! extension, `[E]` the extension and `[C]` a counter, what it makes of each name, and
//! renaming in two steps so that names can be swapped.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Why the new names cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not a name (empty, "/" in it, "." or "..").
    Invalid(String),
    /// Two entries would get it.
    Twice(String),
    /// Another entry of that folder has it.
    Taken(String),
}

/// `name` as the pattern makes it; `counter` is padded to `width` digits.
pub fn new_name(pattern: &str, name: &str, dir: bool, counter: usize, width: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !dir => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    };
    // No extension: the dot before [E] goes too.
    let pattern = if ext.is_empty() {
        pattern.replace(".[E]", "[E]")
    } else {
        pattern.to_string()
    };
    pattern
        .replace("[N]", stem)
        .replace("[E]", ext)
        .replace("[C]", &format!("{counter:0width$}"))
}

/// The renames the pattern asks for (entries keeping their name left out), and the first
/// problem with them.
pub fn plan(items: &[PathBuf], pattern: &str) -> (Vec<(PathBuf, String)>, Option<Problem>) {
    let width = items.len().to_string().len();
    let mut moves = Vec::new();
    let mut problem = None;
    let mut seen = HashSet::new();
    let olds: HashSet<&Path> = items.iter().map(PathBuf::as_path).collect();
    for (i, path) in items.iter().enumerate() {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let new = new_name(pattern, &name, path.is_dir(), i + 1, width)
            .trim()
            .to_string();
        let dir = path.parent().unwrap_or(Path::new("/"));
        let to = dir.join(&new);
        if problem.is_none() {
            if jantar_xdg::files::valid_name(&new).is_err() {
                problem = Some(Problem::Invalid(new.clone()));
            } else if !seen.insert(to.clone()) {
                problem = Some(Problem::Twice(new.clone()));
            } else if new != name && !olds.contains(to.as_path()) && std::fs::symlink_metadata(&to).is_ok() {
                problem = Some(Problem::Taken(new.clone()));
            }
        }
        if new != name {
            moves.push((path.clone(), new));
        }
    }
    (moves, problem)
}

/// Renames: each first to a passing name, then to its new one, so that `a` and `b` can
/// swap. One that fails gets its old name back. Returns the failures, "name: error".
pub fn apply(moves: &[(PathBuf, String)]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut passing = Vec::new();
    for (i, (path, new)) in moves.iter().enumerate() {
        let tmp = format!(".amber-rename-{}-{i}", std::process::id());
        match jantar_xdg::files::rename(path, &tmp) {
            Ok(at) => passing.push((at, path, new)),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    for (at, old, new) in passing {
        if let Err(e) = jantar_xdg::files::rename(&at, new) {
            errors.push(format!("{}: {e}", old.display()));
            if let Some(name) = old.file_name() {
                let _ = jantar_xdg::files::rename(&at, &name.to_string_lossy());
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(new_name("[N].[E]", "a.tar.gz", false, 1, 1), "a.tar.gz");
        assert_eq!(new_name("foto-[C].[E]", "IMG_1.JPG", false, 7, 3), "foto-007.JPG");
        assert_eq!(new_name("[N]-old.[E]", "Makefile", false, 1, 1), "Makefile-old");
        assert_eq!(new_name("[N].[E]", ".bashrc", false, 1, 1), ".bashrc");
        assert_eq!(new_name("[N]_[C]", "v1.2", true, 2, 1), "v1.2_2");
    }

    #[test]
    fn planning_and_swapping() {
        let dir = std::env::temp_dir().join(format!("amber-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        for (f, text) in [("a.txt", "A"), ("b.txt", "B"), ("c.md", "C")] {
            std::fs::write(dir.join(f), text).expect("write");
        }
        let items = vec![dir.join("a.txt"), dir.join("b.txt")];
        assert_eq!(plan(&items, "x.[E]").1, Some(Problem::Twice("x.txt".into())));
        assert_eq!(plan(&items, "c.md[C]").1, None);
        assert_eq!(plan(&items, "c.[C]").1, None);
        assert_eq!(plan(&items[..1], "c.md").1, Some(Problem::Taken("c.md".into())));
        assert_eq!(plan(&items, "a/[C]").1, Some(Problem::Invalid("a/1".into())));
        assert_eq!(plan(&items, "[N].[E]").0, []);
        // a and b swap through the passing names.
        let swap = vec![
            (dir.join("a.txt"), "b.txt".into()),
            (dir.join("b.txt"), "a.txt".into()),
        ];
        assert!(apply(&swap).is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).expect("read"), "B");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).expect("read"), "A");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
