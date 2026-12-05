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

/// `cmd` wrapped in a terminal: `$TERMINAL`, else the first known terminal installed.
/// None when there is none.
pub fn wrap(cmd: &[String]) -> Option<Vec<String>> {
    let term = std::env::var("TERMINAL")
        .ok()
        .filter(|t| !t.is_empty())
        .or_else(|| KNOWN.iter().find(|t| in_path(t)).map(|t| t.to_string()))?;
    Some(wrap_with(&term, cmd))
}

/// How each terminal takes the command to run.
pub fn wrap_with(term: &str, cmd: &[String]) -> Vec<String> {
    let name = term.rsplit('/').next().unwrap_or(term);
    let mut out = vec![term.to_string()];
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
