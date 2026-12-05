//! Where icons stand: grid cells by item id, kept in `$XDG_STATE_HOME/jantar/desktop-icons`
//! (state, not configuration: it changes with every move). One line per icon:
//! `column<TAB>row<TAB>id`.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct Positions {
    cells: HashMap<String, (u32, u32)>,
    path: Option<PathBuf>,
}

impl Positions {
    pub fn load() -> Self {
        let path = jantar_xdg::dirs::state_home().map(|d| d.join("jantar/desktop-icons"));
        let text = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let mut cells = parse(&text);
        migrate(&mut cells);
        Self { cells, path }
    }

    pub fn get(&self, id: &str) -> Option<(u32, u32)> {
        self.cells.get(id).copied()
    }

    pub fn set(&mut self, id: &str, cell: (u32, u32)) {
        self.cells.insert(id.to_string(), cell);
    }

    /// Write the file (atomically: a temporary file renamed over it).
    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let mut lines: Vec<String> = self
            .cells
            .iter()
            .map(|(id, (c, r))| format!("{c}\t{r}\t{}", escape(id)))
            .collect();
        lines.sort();
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension(format!("tmp{}", std::process::id()));
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(lines.join("\n").as_bytes())?;
            f.write_all(b"\n")?;
            std::fs::rename(&tmp, path)
        };
        if let Err(e) = write() {
            log::warn!("cannot save icon positions to {}: {e}", path.display());
        }
    }
}

/// Files written before the system icons got ids that no file name can have kept them
/// as `computer` and `trash`.
fn migrate(cells: &mut HashMap<String, (u32, u32)>) {
    for (old, new) in [("computer", "/computer"), ("trash", "/trash")] {
        if !cells.contains_key(new)
            && let Some(cell) = cells.remove(old)
        {
            cells.insert(new.to_string(), cell);
        }
    }
}

fn parse(text: &str) -> HashMap<String, (u32, u32)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let c = parts.next()?.parse().ok()?;
            let r = parts.next()?.parse().ok()?;
            let id = parts.next()?;
            (!id.is_empty()).then(|| (unescape(id), (c, r)))
        })
        .collect()
}

/// A file name may contain a newline (and a backslash): one line per icon needs them
/// escaped.
fn escape(id: &str) -> String {
    id.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    let mut chars = id.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_with_tabs_in_names() {
        let cells = parse("0\t1\tcomputer\n2\t0\tMy file.pdf\nbad line\n1\tx\tz\n");
        assert_eq!(cells.len(), 2);
        assert_eq!(cells.get("My file.pdf"), Some(&(2, 0)));
    }

    #[test]
    fn old_system_icon_ids_are_moved() {
        let mut cells = parse("0\t1\tcomputer\n0\t2\ttrash\n3\t0\t/trash\n");
        migrate(&mut cells);
        assert_eq!(cells.get("/computer"), Some(&(0, 1)));
        // The new id wins when both are there.
        assert_eq!(cells.get("/trash"), Some(&(3, 0)));
    }

    #[test]
    fn newlines_and_backslashes_round_trip() {
        for id in ["a\nb", "c:\\dir\\n", "plain"] {
            let line = format!("1\t2\t{}", escape(id));
            assert!(!line.contains('\n'));
            assert_eq!(parse(&line).get(id), Some(&(1, 2)), "{id:?}");
        }
    }
}
