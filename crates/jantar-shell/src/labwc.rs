//! The labwc configuration of the session, made from the shipped one and the settings of
//! `jantar.toml` that labwc applies: the key of the quake terminal (`[term.quake] key`) and
//! the keyboard (`[keyboard]`).
//!
//! jantar-session writes it before labwc starts (`jantar-shell labwc-config`) and starts
//! labwc on it, exporting `JANTAR_LABWC_SHIPPED` (the shipped directory). The shell writes it
//! again when those settings change and asks labwc to read it again (`labwc --reconfigure`),
//! so a new layout or key works at once. A user's own `~/.config/jantar/labwc` is used as it
//! is: the session exports nothing then, and nothing is written.
//!
//! The directory is `$XDG_RUNTIME_DIR/jantar/labwc`: `rc.xml` and `environment` are written,
//! the other shipped files are links to the shipped ones.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use jantar_config::Config;

/// Set by jantar-session when labwc runs on the generated configuration.
const SHIPPED_ENV: &str = "JANTAR_LABWC_SHIPPED";

/// The command whose key binding is `[term.quake] key`.
const QUAKE_COMMAND: &str = "jantar-term --toggle";

/// `jantar-shell labwc-config`: write the configuration and print its directory.
pub fn main(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("usage: jantar-shell labwc-config  (with {SHIPPED_ENV} set)");
        return ExitCode::from(2);
    }
    let (Some(shipped), Some(dir)) = (shipped_dir(), dir()) else {
        eprintln!("jantar-shell labwc-config: {SHIPPED_ENV} or XDG_RUNTIME_DIR not set");
        return ExitCode::FAILURE;
    };
    // A broken jantar.toml must not stop the session: its defaults then.
    let config = jantar_config::default_path()
        .and_then(|p| crate::read_config(&p).ok())
        .unwrap_or_default();
    match write(&config, &shipped, &dir) {
        Ok(_) => {
            println!("{}", dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("jantar-shell labwc-config: {}: {e}", dir.display());
            ExitCode::FAILURE
        }
    }
}

/// Write the configuration again if labwc runs on the generated one; true when it changed
/// (labwc should then read it again).
pub fn sync(config: &Config) -> bool {
    let (Some(shipped), Some(dir)) = (shipped_dir(), dir()) else {
        return false;
    };
    match write(config, &shipped, &dir) {
        Ok(changed) => changed,
        Err(e) => {
            log::warn!("labwc configuration {}: {e}", dir.display());
            false
        }
    }
}

fn shipped_dir() -> Option<PathBuf> {
    std::env::var_os(SHIPPED_ENV)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn dir() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty())?;
    Some(PathBuf::from(runtime).join("jantar/labwc"))
}

/// Write `dir` from `shipped` and `config`; true when `rc.xml` or `environment` changed.
fn write(config: &Config, shipped: &Path, dir: &Path) -> io::Result<bool> {
    let template = fs::read_to_string(shipped.join("rc.xml"))?;
    let rc = render_rc(&template, config);
    fs::create_dir_all(dir)?;
    let mut changed = replace(&dir.join("rc.xml"), &rc)?;
    changed |= replace(&dir.join("environment"), &render_environment(config))?;
    let shipped = fs::canonicalize(shipped)?;
    for entry in fs::read_dir(&shipped)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "rc.xml" || name == "environment" {
            continue;
        }
        let link = dir.join(&name);
        let target = shipped.join(&name);
        if fs::read_link(&link).is_ok_and(|t| t == target) {
            continue;
        }
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link)?;
    }
    Ok(changed)
}

/// Write `text` to `path` through a temporary file, unless it holds it already.
fn replace(path: &Path, text: &str) -> io::Result<bool> {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)?;
    Ok(true)
}

/// The shipped `rc.xml` with the quake key and the keyboard settings.
fn render_rc(template: &str, config: &Config) -> String {
    let mut rc = template.to_owned();
    // The key attribute of the keybind that runs the quake command (values are checked
    // when jantar.toml is read: letters, digits, `_` and `-`, nothing to escape).
    if let Some(command) = rc.find(&format!("command=\"{QUAKE_COMMAND}\""))
        && let Some(keybind) = rc[..command].rfind("<keybind key=\"")
    {
        let start = keybind + "<keybind key=\"".len();
        if let Some(len) = rc[start..].find('"') {
            rc.replace_range(start..start + len, config.term.quake.key.as_str());
        }
    }
    let k = &config.keyboard;
    let settings = format!(
        "<keyboard>\n    <numlock>{}</numlock>\n    <repeatDelay>{}</repeatDelay>\n    <repeatRate>{}</repeatRate>",
        if k.numlock { "on" } else { "off" },
        k.repeat_delay.get(),
        k.repeat_rate.get(),
    );
    if let Some(at) = rc.find("<keyboard>") {
        rc.replace_range(at..at + "<keyboard>".len(), &settings);
    }
    rc
}

/// labwc's `environment`: the xkb settings. Unset ones are the system's, which
/// jantar-session keeps in `JANTAR_SYSTEM_XKB_*` (labwc expands `$VARIABLE`).
fn render_environment(config: &Config) -> String {
    let k = &config.keyboard;
    let value = |own: &str, system: &str| {
        if own.is_empty() {
            format!("${system}")
        } else {
            own.to_owned()
        }
    };
    // The variant belongs to the layout: the system's with the system's layout only.
    let (layout, variant) = if k.layout.is_empty() {
        (
            value("", "JANTAR_SYSTEM_XKB_LAYOUT"),
            value("", "JANTAR_SYSTEM_XKB_VARIANT"),
        )
    } else {
        (k.layout.as_str().to_owned(), k.variant.as_str().to_owned())
    };
    format!(
        "# Written by jantar-shell from jantar.toml ([keyboard]); changes here are lost.\n\
         XKB_DEFAULT_LAYOUT={layout}\n\
         XKB_DEFAULT_VARIANT={variant}\n\
         XKB_DEFAULT_OPTIONS={}\n",
        value(k.options.as_str(), "JANTAR_SYSTEM_XKB_OPTIONS"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = include_str!("../../../dist/labwc/rc.xml");

    fn config(text: &str) -> Config {
        jantar_config::parse(text)
            .map(|l| l.config)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn defaults_keep_f12_and_turn_numlock_on() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert!(rc.contains("<keybind key=\"F12\" overrideInhibition=\"yes\">"));
        assert!(rc.contains("<numlock>on</numlock>"));
        assert!(rc.contains("<repeatDelay>600</repeatDelay>"));
        assert_eq!(rc.matches("<keyboard>").count(), 1);
    }

    #[test]
    fn the_quake_key_is_replaced() {
        let rc = render_rc(
            SHIPPED,
            &config("[term.quake]\nkey = \"W-grave\"\n[keyboard]\nnumlock = false\n"),
        );
        assert!(rc.contains("<keybind key=\"W-grave\" overrideInhibition=\"yes\">"));
        assert!(!rc.contains("\"F12\""));
        assert!(rc.contains("<numlock>off</numlock>"));
        // The other bindings stay.
        assert!(rc.contains("<keybind key=\"W-Return\">"));
    }

    #[test]
    fn environment_falls_back_to_the_system() {
        let env = render_environment(&Config::default());
        assert!(env.contains("XKB_DEFAULT_LAYOUT=$JANTAR_SYSTEM_XKB_LAYOUT\n"));
        assert!(env.contains("XKB_DEFAULT_VARIANT=$JANTAR_SYSTEM_XKB_VARIANT\n"));
        let env = render_environment(&config(
            "[keyboard]\nlayout = \"pl,us\"\noptions = \"grp:alt_shift_toggle\"\n",
        ));
        assert!(env.contains("XKB_DEFAULT_LAYOUT=pl,us\n"));
        assert!(env.contains("XKB_DEFAULT_VARIANT=\n"));
        assert!(env.contains("XKB_DEFAULT_OPTIONS=grp:alt_shift_toggle\n"));
    }

    #[test]
    fn write_links_the_other_files_and_reports_changes() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("jantar-labwc-{}", std::process::id()));
        let shipped = root.join("shipped");
        let out = root.join("out");
        fs::create_dir_all(&shipped)?;
        fs::write(shipped.join("rc.xml"), SHIPPED)?;
        fs::write(shipped.join("menu.xml"), "<menu/>")?;
        let c = Config::default();
        assert!(write(&c, &shipped, &out)?);
        assert!(!write(&c, &shipped, &out)?);
        assert_eq!(fs::read_to_string(out.join("menu.xml"))?, "<menu/>");
        assert!(write(&config("[keyboard]\nnumlock = false\n"), &shipped, &out)?);
        fs::remove_dir_all(&root)
    }
}
