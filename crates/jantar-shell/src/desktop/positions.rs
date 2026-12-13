//! Where icons stand: grid cells by item id, kept in `$XDG_STATE_HOME/jantar/desktop-icons`
//! (state, not configuration: it changes with every move). One line per icon:
//! `column<TAB>row<TAB>id`, or `@output<TAB>column<TAB>row<TAB>id` for an icon on a
//! named monitor (connector name; without it, the main monitor). The output comes
//! first because an id may contain tabs.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

/// A saved place: the monitor (None: the main one) and the cell on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub output: Option<String>,
    pub cell: (u32, u32),
}

#[derive(Debug, Default)]
pub struct Positions {
    cells: HashMap<String, Place>,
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

    pub fn get(&self, id: &str) -> Option<&Place> {
        self.cells.get(id)
    }

    pub fn set(&mut self, id: &str, output: &str, cell: (u32, u32)) {
        let output = (!output.is_empty()).then(|| output.to_string());
        self.cells.insert(id.to_string(), Place { output, cell });
    }

    /// Item `old` was renamed to `new`: the new name takes its place.
    pub fn copy(&mut self, old: &str, new: &str) {
        if let Some(p) = self.cells.get(old).cloned() {
            self.cells.insert(new.to_string(), p);
        }
    }

    /// Write the file (atomically: a temporary file renamed over it).
    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let mut lines: Vec<String> = self.cells.iter().map(|(id, p)| line(id, p)).collect();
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

fn line(id: &str, p: &Place) -> String {
    let (c, r) = p.cell;
    match &p.output {
        Some(o) => format!("@{o}\t{c}\t{r}\t{}", escape(id)),
        None => format!("{c}\t{r}\t{}", escape(id)),
    }
}

/// Files written before the system icons got ids that no file name can have kept them
/// as `computer` and `trash`.
fn migrate(cells: &mut HashMap<String, Place>) {
    for (old, new) in [("computer", "/computer"), ("trash", "/trash")] {
        if !cells.contains_key(new)
            && let Some(cell) = cells.remove(old)
        {
            cells.insert(new.to_string(), cell);
        }
    }
}

fn parse(text: &str) -> HashMap<String, Place> {
    text.lines()
        .filter_map(|line| {
            let (output, rest) = match line.strip_prefix('@') {
                Some(l) => {
                    let (o, rest) = l.split_once('\t')?;
                    (Some(o.to_string()).filter(|o| !o.is_empty()), rest)
                }
                None => (None, line),
            };
            let mut parts = rest.splitn(3, '\t');
            let c = parts.next()?.parse().ok()?;
            let r = parts.next()?.parse().ok()?;
            let id = parts.next()?;
            (!id.is_empty()).then(|| {
                let place = Place { output, cell: (c, r) };
                (unescape(id), place)
            })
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

    fn cell(cells: &HashMap<String, Place>, id: &str) -> Option<(u32, u32)> {
        cells.get(id).map(|p| p.cell)
    }

    #[test]
    fn lines_with_tabs_in_names() {
        let cells = parse("0\t1\tcomputer\n2\t0\tMy file.pdf\nbad line\n1\tx\tz\n0\t0\ta\tb\n");
        assert_eq!(cells.len(), 3);
        assert_eq!(cell(&cells, "My file.pdf"), Some((2, 0)));
        assert_eq!(cell(&cells, "a\tb"), Some((0, 0)));
    }

    #[test]
    fn icons_on_named_monitors() {
        let cells = parse("@HDMI-A-1\t3\t2\tphoto.jpg\n1\t1\tnote.txt\n@\t1\t2\tx\n@DP-1\tbad\n");
        assert_eq!(
            cells.get("photo.jpg"),
            Some(&Place {
                output: Some("HDMI-A-1".into()),
                cell: (3, 2)
            })
        );
        assert_eq!(cells.get("note.txt").map(|p| p.output.clone()), Some(None));
        assert_eq!(cells.get("x").map(|p| p.output.clone()), Some(None));
        assert_eq!(cells.len(), 3);
        for (id, p) in &cells {
            assert_eq!(parse(&line(id, p)).get(id), Some(p), "{id:?}");
        }
    }

    #[test]
    fn old_system_icon_ids_are_moved() {
        let mut cells = parse("0\t1\tcomputer\n0\t2\ttrash\n3\t0\t/trash\n");
        migrate(&mut cells);
        assert_eq!(cell(&cells, "/computer"), Some((0, 1)));
        // The new id wins when both are there.
        assert_eq!(cell(&cells, "/trash"), Some((3, 0)));
    }

    #[test]
    fn newlines_and_backslashes_round_trip() {
        for id in ["a\nb", "c:\\dir\\n", "plain"] {
            let line = format!("1\t2\t{}", escape(id));
            assert!(!line.contains('\n'));
            assert_eq!(cell(&parse(&line), id), Some((1, 2)), "{id:?}");
        }
    }
}
