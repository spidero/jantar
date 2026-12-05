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
        Self {
            cells: parse(&text),
            path,
        }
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
            .map(|(id, (c, r))| format!("{c}\t{r}\t{id}"))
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

fn parse(text: &str) -> HashMap<String, (u32, u32)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let c = parts.next()?.parse().ok()?;
            let r = parts.next()?.parse().ok()?;
            let id = parts.next()?;
            (!id.is_empty()).then(|| (id.to_string(), (c, r)))
        })
        .collect()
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
}
