//! Renaming many entries at once (Ctrl+M), with Total Commander's tokens: a pattern makes
//! each name out of the old one, its time and a counter, then a text is replaced in it and
//! its letters made small or capital. Renaming goes in two steps so that names can be
//! swapped.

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
    /// The text to find is not a regular expression.
    Regex(String),
}

/// What is done to the letters of the new name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    #[default]
    Same,
    Lower,
    Upper,
    /// Only the first letter capital.
    First,
    /// The first letter of each word capital.
    Words,
}

impl Case {
    /// In the order the form offers them.
    pub const ALL: [Case; 5] = [Case::Same, Case::Lower, Case::Upper, Case::First, Case::Words];
}

/// How the new names are made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rule {
    /// `[N]` the name without its extension, `[E]` the extension, `[C]` a counter, `[P]`
    /// the folder, `[Y][M][D][h][m][s]`, `[y]`, `[d]`, `[t]` the entry's time. `[N2-5]`,
    /// `[N2,3]`, `[N-3-]` take a part, `[C10+5:3]` counts 010, 015…; after `[U]`, `[L]`,
    /// `[F]` letters are capital, small, capital at words' starts, until `[n]`.
    pub mask: String,
    pub find: String,
    pub replace: String,
    /// `find` is a regular expression (`$1` in `replace` is its first group).
    pub regex: bool,
    pub case: Case,
}

/// One entry to be renamed.
struct Item<'a> {
    name: &'a str,
    dir: bool,
    /// The name of the folder it is in.
    folder: &'a str,
    mtime: i64,
    /// Its place in the list, from 0, and how many digits its counter gets.
    index: usize,
    width: usize,
}

/// `name` in letters of `case`.
fn cased(name: &str, case: Case) -> String {
    match case {
        Case::Same => name.to_string(),
        Case::Lower => name.to_lowercase(),
        Case::Upper => name.to_uppercase(),
        Case::First => {
            let mut c = name.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase()
                    .chain(c.as_str().to_lowercase().chars())
                    .collect()
            })
        }
        Case::Words => {
            let mut inside = false;
            let mut out = String::with_capacity(name.len());
            for c in name.chars() {
                if inside {
                    out.extend(c.to_lowercase());
                } else {
                    out.extend(c.to_uppercase());
                }
                // An extension is not a word of its own ("Photo.jpg").
                inside = c.is_alphanumeric() || matches!(c, '.' | '\'');
            }
            out
        }
    }
}

/// The number `text` starts with, and the rest.
fn number(text: &str) -> Option<(usize, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// The part of `text` a token like `2-5` asks for (characters from 1): `2` one, `2-5`,
/// `2-` to the end, `2,3` three of them, and `-3` counted from the end (`-3-`, `-3,2`).
fn part(text: &str, spec: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let place = |spec: &str| -> Option<(isize, usize)> {
        let (back, digits) = match spec.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, spec),
        };
        let (n, rest) = number(digits).filter(|(n, _)| *n > 0)?;
        let n = isize::try_from(n).ok()?;
        let at = if back { chars.len() as isize - n } else { n - 1 };
        Some((at, rest.len()))
    };
    let (from, left) = place(spec)?;
    let rest = &spec[spec.len() - left..];
    // The end, exclusive.
    let to = if rest.is_empty() {
        from + 1
    } else if rest == "-" {
        chars.len() as isize
    } else if let Some(count) = rest.strip_prefix(',') {
        let (n, over) = number(count)?;
        if !over.is_empty() {
            return None;
        }
        from.max(0).saturating_add(isize::try_from(n).ok()?)
    } else {
        let (at, over) = place(rest.strip_prefix('-')?)?;
        if over > 0 {
            return None;
        }
        at + 1
    };
    let from = from.max(0) as usize;
    let to = to.clamp(0, chars.len() as isize) as usize;
    Some(chars.get(from..to).unwrap_or_default().iter().collect())
}

/// A counter's text: `spec` is what follows the C (`10+5:3`, each part may be missing).
fn counter(spec: &str, index: usize, width: usize) -> Option<String> {
    let (start, rest) = if spec.starts_with(|c: char| c.is_ascii_digit()) {
        number(spec)?
    } else {
        (1, spec)
    };
    let (step, rest) = match rest.strip_prefix('+') {
        Some(r) => number(r)?,
        None => (1, rest),
    };
    let (width, rest) = match rest.strip_prefix(':') {
        Some(r) => number(r)?,
        None => (width, rest),
    };
    if !rest.is_empty() {
        return None;
    }
    let n = index.checked_mul(step)?.checked_add(start)?;
    Some(format!("{n:0width$}", width = width.min(20)))
}

/// `mask` filled in for `it`. What is not a token stays as typed.
fn fill(mask: &str, it: &Item) -> String {
    let (stem, ext) = match it.name.rfind('.') {
        Some(i) if i > 0 && !it.dir => (&it.name[..i], &it.name[i + 1..]),
        _ => (it.name, ""),
    };
    let time = |format: &str| {
        jiff::Timestamp::from_second(it.mtime)
            .ok()
            .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
            .and_then(|z| jantar_config::time::format(format, &z))
    };
    let mut out = String::new();
    // The letters written since the last [U], [L], [F] or [n], and their case.
    let (mut run, mut case) = (String::new(), Case::Same);
    let mut rest = mask;
    while let Some(c) = rest.chars().next() {
        let token = (c == '[')
            .then(|| rest.find(']').map(|end| &rest[1..end]))
            .flatten();
        let Some(token) = token else {
            run.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        let letters = match token {
            "U" => Some(Case::Upper),
            "L" => Some(Case::Lower),
            "F" => Some(Case::Words),
            "n" => Some(Case::Same),
            _ => None,
        };
        if let Some(next) = letters {
            out += &cased(&run, case);
            run.clear();
            case = next;
            rest = &rest[token.len() + 2..];
            continue;
        }
        let made = match token {
            "N" => Some(stem.to_string()),
            "E" => Some(ext.to_string()),
            "P" => Some(it.folder.to_string()),
            "Y" => time("%Y"),
            "y" => time("%y"),
            "M" => time("%m"),
            "D" => time("%d"),
            "h" => time("%H"),
            "m" => time("%M"),
            "s" => time("%S"),
            "d" => time("%Y-%m-%d"),
            "t" => time("%H.%M.%S"),
            _ => match token.split_at_checked(1) {
                Some(("N", spec)) => part(stem, spec),
                Some(("E", spec)) => part(ext, spec),
                Some(("P", spec)) => part(it.folder, spec),
                Some(("C", spec)) => counter(spec, it.index, it.width),
                _ => None,
            },
        };
        match made {
            Some(text) => {
                // No extension: the dot before [E] goes too.
                if ext.is_empty() && token.starts_with('E') && run.ends_with('.') {
                    run.pop();
                }
                run += &text;
                rest = &rest[token.len() + 2..];
            }
            None => {
                run.push('[');
                rest = &rest[1..];
            }
        }
    }
    out + &cased(&run, case)
}

/// The renames the rule asks for (entries keeping their name left out), and the first
/// problem with them.
pub fn plan(items: &[PathBuf], rule: &Rule) -> (Vec<(PathBuf, String)>, Option<Problem>) {
    use std::os::unix::fs::MetadataExt;
    let find = if rule.regex && !rule.find.is_empty() {
        match regex::Regex::new(&rule.find) {
            Ok(re) => Some(re),
            Err(e) => return (Vec::new(), Some(Problem::Regex(crate::query::one_line(&e)))),
        }
    } else {
        None
    };
    let width = items.len().to_string().len();
    let mut moves = Vec::new();
    let mut problem = None;
    let mut seen = HashSet::new();
    let olds: HashSet<&Path> = items.iter().map(PathBuf::as_path).collect();
    for (index, path) in items.iter().enumerate() {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let dir = path.parent().unwrap_or(Path::new("/"));
        let folder = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta = path.metadata().ok();
        let new = fill(
            &rule.mask,
            &Item {
                name: &name,
                dir: meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
                folder: &folder,
                mtime: meta.as_ref().map_or(0, MetadataExt::mtime),
                index,
                width,
            },
        );
        let new = match &find {
            Some(re) => re.replace_all(&new, rule.replace.as_str()).into_owned(),
            None if !rule.find.is_empty() => new.replace(&rule.find, &rule.replace),
            None => new,
        };
        let new = cased(&new, rule.case).trim().to_string();
        let to = dir.join(&new);
        if problem.is_none() {
            if jantar_xdg::files::valid_name(&new).is_err() {
                problem = Some(Problem::Invalid(new.clone()));
            } else if !seen.insert(to.clone()) {
                problem = Some(Problem::Twice(new.clone()));
            } else if new != name && !olds.contains(to.as_path()) && taken(&to, items) {
                problem = Some(Problem::Taken(new.clone()));
            }
        }
        if new != name {
            moves.push((path.clone(), new));
        }
    }
    (moves, problem)
}

/// Another file has the name `to`. On a file system that ignores case (FAT, exFAT) the one
/// found may be the renamed file itself, under its old name.
fn taken(to: &Path, items: &[PathBuf]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(there) = to.symlink_metadata() else {
        return false;
    };
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let name = lower(to);
    !items.iter().any(|old| {
        lower(old) == name
            && old
                .symlink_metadata()
                .is_ok_and(|m| (m.dev(), m.ino()) == (there.dev(), there.ino()))
    })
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

    fn new_name(mask: &str, name: &str, dir: bool, index: usize, width: usize) -> String {
        fill(
            mask,
            &Item {
                name,
                dir,
                folder: "Gdańsk",
                mtime: 0,
                index: index - 1,
                width,
            },
        )
    }

    #[test]
    fn names() {
        assert_eq!(new_name("[N].[E]", "a.tar.gz", false, 1, 1), "a.tar.gz");
        assert_eq!(new_name("foto-[C].[E]", "IMG_1.JPG", false, 7, 3), "foto-007.JPG");
        assert_eq!(new_name("[N]-old.[E]", "Makefile", false, 1, 1), "Makefile-old");
        assert_eq!(new_name("[N].[E]", ".bashrc", false, 1, 1), ".bashrc");
        assert_eq!(new_name("[N]_[C]", "v1.2", true, 2, 1), "v1.2_2");
    }

    #[test]
    fn parts_of_names() {
        let n = |mask: &str| new_name(mask, "Zażółć.txt", false, 1, 1);
        assert_eq!(n("[N1]"), "Z");
        assert_eq!(n("[N2-4]"), "ażó");
        assert_eq!(n("[N5-]"), "łć");
        assert_eq!(n("[N2,2]"), "aż");
        assert_eq!(n("[N-2-]"), "łć");
        assert_eq!(n("[N-3,2]"), "ół");
        assert_eq!(n("[N2--2]"), "ażół");
        assert_eq!(n("[N9]x[N4-2]"), "x", "past the end or backwards: nothing");
        assert_eq!(n("[E1-2]"), "tx");
        assert_eq!(n("[P1-3]"), "Gda");
        assert_eq!(n("[N0][x][N-][N"), "[N0][x][N-][N", "not tokens: as typed");
    }

    #[test]
    fn counters_and_letters() {
        let c = |mask: &str, i| new_name(mask, "a.b", false, i, 2);
        assert_eq!(c("[C]", 3), "03");
        assert_eq!(c("[C10+5:3]", 3), "020");
        assert_eq!(c("[C+10]", 2), "11");
        assert_eq!(c("[C100]", 1), "100");
        assert_eq!(c("[Cx]", 1), "[Cx]");
        let n = |mask: &str| new_name(mask, "ala ma KOTA.TXT", false, 1, 1);
        assert_eq!(n("[U][N][n].[E]"), "ALA MA KOTA.TXT");
        assert_eq!(n("[F][N][L].[E]"), "Ala Ma Kota.txt");
        assert_eq!(cased("żółta ŁÓDŹ.JPG", Case::First), "Żółta łódź.jpg");
        assert_eq!(cased("żółta ŁÓDŹ.JPG", Case::Words), "Żółta Łódź.jpg");
    }

    #[test]
    fn planning_and_swapping() {
        let dir = std::env::temp_dir().join(format!("amber-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        for (f, text) in [("a.txt", "A"), ("b.txt", "B"), ("c.md", "C")] {
            std::fs::write(dir.join(f), text).expect("write");
        }
        let rule = |mask: &str| Rule {
            mask: mask.into(),
            ..Rule::default()
        };
        let items = vec![dir.join("a.txt"), dir.join("b.txt")];
        assert_eq!(
            plan(&items, &rule("x.[E]")).1,
            Some(Problem::Twice("x.txt".into()))
        );
        assert_eq!(plan(&items, &rule("c.md[C]")).1, None);
        assert_eq!(plan(&items, &rule("c.[C]")).1, None);
        assert_eq!(
            plan(&items[..1], &rule("c.md")).1,
            Some(Problem::Taken("c.md".into()))
        );
        assert_eq!(
            plan(&items, &rule("a/[C]")).1,
            Some(Problem::Invalid("a/1".into()))
        );
        assert_eq!(plan(&items, &rule("[N].[E]")).0, []);

        // Find and replace, plain and by an expression with groups.
        let mut r = rule("[N].[E]");
        (r.find, r.replace) = (".".into(), "_".into());
        assert_eq!(plan(&items[..1], &r).0[0].1, "a_txt");
        (r.find, r.replace, r.regex) = ("^(.)\\.(t)".into(), "$2-$1.".into(), true);
        assert_eq!(plan(&items[..1], &r).0[0].1, "t-a.xt");
        r.find = "(".into();
        assert!(matches!(plan(&items, &r).1, Some(Problem::Regex(_))));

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
