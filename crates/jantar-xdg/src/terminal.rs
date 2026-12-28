//! Running a command in a terminal window (desktop entries with `Terminal=true`).

use std::path::Path;

/// Terminals tried in order when `$TERMINAL` is not set; `x-terminal-emulator` is the
/// Debian/Ubuntu choice of the system (`update-alternatives`).
const KNOWN: [&str; 9] = [
    "x-terminal-emulator",
    "foot",
    "kitty",
    "alacritty",
    "wezterm",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "xterm",
];

/// `cmd` wrapped in a terminal: `$TERMINAL` (a program, possibly with options:
/// `kitty --single-instance`), else the first known terminal installed. None when there
/// is none.
pub fn wrap(cmd: &[String]) -> Option<Vec<String>> {
    let term = std::env::var("TERMINAL")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| KNOWN.iter().find(|t| in_path(t)).map(|t| t.to_string()))?;
    Some(wrap_with(&term, cmd))
}

/// A terminal window with the user's shell: `$TERMINAL`, else the first known terminal
/// installed (Jantar's own the last: elsewhere it is not the system's). None when there
/// is none.
pub fn shell() -> Option<Vec<String>> {
    let term = std::env::var("TERMINAL")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            KNOWN
                .iter()
                .chain(&["jantar-term"])
                .find(|t| in_path(t))
                .map(|t| t.to_string())
        })?;
    Some(term.split_whitespace().map(str::to_string).collect())
}

/// How each terminal takes the command to run; `term` is the program and its options,
/// split on whitespace.
pub fn wrap_with(term: &str, cmd: &[String]) -> Vec<String> {
    let mut out: Vec<String> = term.split_whitespace().map(str::to_string).collect();
    let program = out.first().map_or("", String::as_str);
    let name = program.rsplit('/').next().unwrap_or(program);
    match name {
        // The command follows the options directly.
        "foot" | "kitty" => out.push("--".into()),
        "wezterm" => out.extend(["start".into(), "--".into()]),
        "gnome-terminal" => out.push("--".into()),
        "xfce4-terminal" => out.push("-x".into()),
        // xterm, konsole, alacritty, x-terminal-emulator (Debian policy) and most others.
        _ => out.push("-e".into()),
    }
    out.extend(cmd.iter().cloned());
    out
}

/// `cmd` for a desktop entry: wrapped in a terminal when it asks for one. None (with a
/// warning) when it needs a terminal and there is none: run without one, a terminal
/// program would have no window and nothing would show.
pub fn command_for(cmd: Vec<String>, terminal: bool) -> Option<Vec<String>> {
    if !terminal {
        return Some(cmd);
    }
    let wrapped = wrap(&cmd);
    if wrapped.is_none() {
        log::warn!("{}: needs a terminal, none found (set $TERMINAL)", cmd.join(" "));
    }
    wrapped
}

fn in_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|d| {
            std::fs::metadata(Path::new(&d).join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_styles() {
        let cmd = vec!["htop".to_string(), "-d".to_string(), "5".to_string()];
        assert_eq!(wrap_with("foot", &cmd), ["foot", "--", "htop", "-d", "5"]);
        assert_eq!(
            wrap_with("/usr/bin/xterm", &cmd),
            ["/usr/bin/xterm", "-e", "htop", "-d", "5"]
        );
        assert_eq!(wrap_with("wezterm", &cmd)[..3], ["wezterm", "start", "--"]);
    }
}
