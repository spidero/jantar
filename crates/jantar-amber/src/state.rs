//! The tabs and folders of the last session (`[amber] remember`), kept in
//! `$XDG_STATE_HOME/jantar/amber-tabs`: one line per tab, `L` or `R` for the panel, `*`
//! after it for the tab shown, a space and the folder; `active R` when the right panel had
//! the focus; `split 0.620` when the left panel took more or less than half the width;
//! `sidebar 260` when the sidebar's width (logical pixels) was changed; `icons L` or `list L` when a panel was not shown the way the settings say.

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// The folders of the tabs of each panel.
    pub tabs: [Vec<PathBuf>; 2],
    /// The tab shown in each panel.
    pub shown: [usize; 2],
    pub active: usize,
    /// The left panel's part of the width.
    pub split: f32,
    /// The sidebar's width in logical pixels, when not the usual one.
    pub sidebar: Option<f32>,
    /// The panels shown as icons (or not), where not as `[amber] view` says.
    pub icons: [Option<bool>; 2],
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            tabs: Default::default(),
            shown: [0, 0],
            active: 0,
            split: 0.5,
            sidebar: None,
            icons: [None, None],
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(jantar_xdg::dirs::state_home()?.join("jantar/amber-tabs"))
}

pub fn load() -> Option<Saved> {
    parse(&std::fs::read_to_string(path()?).ok()?)
}

/// Write `saved` (`None` removes the file: nothing is remembered).
pub fn store(saved: Option<&Saved>) {
    let Some(file) = path() else { return };
    let result = match saved {
        Some(s) => file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, format(s))),
        None => match std::fs::remove_file(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    if let Err(e) = result {
        log::warn!("{}: {e}", file.display());
    }
}

fn recent_path() -> Option<PathBuf> {
    Some(jantar_xdg::dirs::state_home()?.join("jantar/amber-paths"))
}

/// The folders last gone to from the path line (`$XDG_STATE_HOME/jantar/amber-paths`, one
/// per line, the latest first).
pub fn load_recent() -> Vec<PathBuf> {
    let Some(text) = recent_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| l.starts_with('/'))
        .take(crate::pathbar::RECENT)
        .map(PathBuf::from)
        .collect()
}

pub fn store_recent(recent: &[PathBuf]) {
    let Some(file) = recent_path() else { return };
    let text: String = recent
        .iter()
        .filter_map(|p| p.to_str().filter(|d| !d.contains('\n')))
        .map(|d| format!("{d}\n"))
        .collect();
    let result = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&file, text));
    if let Err(e) = result {
        log::warn!("{}: {e}", file.display());
    }
}

fn format(s: &Saved) -> String {
    let mut out = String::new();
    for (side, tabs) in s.tabs.iter().enumerate() {
        for (i, dir) in tabs.iter().enumerate() {
            // A name with a line break cannot be kept in this file: that tab is left out.
            let Some(dir) = dir.to_str().filter(|d| !d.contains('\n')) else {
                continue;
            };
            let star = if i == s.shown[side] { "*" } else { "" };
            out.push_str(&format!("{}{star} {dir}\n", ["L", "R"][side]));
        }
    }
    if s.active == 1 {
        out.push_str("active R\n");
    }
    if (s.split - 0.5).abs() > 0.001 {
        out.push_str(&format!("split {:.3}\n", s.split));
    }
    if let Some(w) = s.sidebar {
        out.push_str(&format!("sidebar {w:.0}\n"));
    }
    for (side, icons) in s.icons.iter().enumerate() {
        if let Some(icons) = icons {
            let view = if *icons { "icons" } else { "list" };
            out.push_str(&format!("{view} {}\n", ["L", "R"][side]));
        }
    }
    out
}

fn parse(text: &str) -> Option<Saved> {
    let mut s = Saved::default();
    for line in text.lines() {
        if line == "active R" {
            s.active = 1;
            continue;
        }
        if let ("icons" | "list", "L" | "R") = line.split_once(' ').unwrap_or_default() {
            s.icons[usize::from(line.ends_with('R'))] = Some(line.starts_with("icons"));
            continue;
        }
        if let Some(v) = line.strip_prefix("split ").and_then(|v| v.parse::<f32>().ok()) {
            if v.is_finite() {
                s.split = v.clamp(0.0, 1.0);
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("sidebar ").and_then(|v| v.parse::<f32>().ok()) {
            s.sidebar = Some(v).filter(|v| v.is_finite() && *v > 0.0);
            continue;
        }
        let Some((head, dir)) = line.split_once(' ') else {
            continue;
        };
        let side = match head.trim_end_matches('*') {
            "L" => 0,
            "R" => 1,
            _ => continue,
        };
        if !dir.starts_with('/') {
            continue;
        }
        if head.ends_with('*') {
            s.shown[side] = s.tabs[side].len();
        }
        s.tabs[side].push(PathBuf::from(dir));
    }
    // Both panels need a folder.
    (!s.tabs[0].is_empty() && !s.tabs[1].is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Saved {
            tabs: [
                vec![PathBuf::from("/home/a"), PathBuf::from("/tmp/with space")],
                vec![PathBuf::from("/")],
            ],
            shown: [1, 0],
            active: 1,
            split: 0.625,
            sidebar: Some(260.0),
            icons: [None, Some(true)],
        };
        assert_eq!(
            format(&s),
            "L /home/a\nL* /tmp/with space\nR* /\nactive R\nsplit 0.625\nsidebar 260\nicons R\n"
        );
        assert_eq!(parse(&format(&s)), Some(s));
    }

    #[test]
    fn bad_lines_are_skipped() {
        let s = parse("X /a\nsidebar inf\nL relative\nL* /a\n\nR /b\n").expect("parsed");
        assert_eq!(s.tabs, [vec![PathBuf::from("/a")], vec![PathBuf::from("/b")]]);
        assert_eq!(s.shown, [0, 0]);
        assert_eq!(s.active, 0);
        assert_eq!(s.sidebar, None);
        assert_eq!(parse("L /a\n"), None);
    }
}
