//! The labwc configuration of the session, made from the shipped one and the settings of
//! `jantar.toml` that labwc applies: the shortcuts (`[keys]`, the quake terminal's
//! `[term.quake] key`), the keyboard (`[keyboard]`), the virtual desktops with their keys
//! (`[desktops]`) and the look of windows (`[windows]`, in Jantar's colors from `[theme]`).
//!
//! jantar-session writes it before labwc starts (`jantar-shell labwc-config`) and starts
//! labwc on it, exporting `JANTAR_LABWC_SHIPPED` (the shipped directory). The shell writes it
//! again when those settings change and asks labwc to read it again (`labwc --reconfigure`),
//! so a new layout or key works at once. A user's own `~/.config/jantar/labwc` is used as it
//! is: the session exports nothing then, and nothing is written.
//!
//! The directory is `$XDG_RUNTIME_DIR/jantar/labwc` (or `$JANTAR_LABWC_DIR`): `rc.xml`,
//! `environment` and `themerc-override` are written, the other shipped files are links to
//! the shipped ones.
//!
//! In the kiosk session (`JANTAR_KIOSK`, see `kiosk.rs`) no shortcuts are written, and the
//! keys that switch to another console are taken off the keyboard.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use jantar_config::{
    Color, Config, DesktopKeys, Desktops, TitleAlign, WINDOWS_THEME_LABWC, Windows, Zone, ZoneSet,
};

/// Set by jantar-session when labwc runs on the generated configuration.
const SHIPPED_ENV: &str = "JANTAR_LABWC_SHIPPED";

/// Set by jantar-kiosk: the session of a single program.
const KIOSK_ENV: &str = "JANTAR_KIOSK";

/// The xkb option without Ctrl+Alt+F1…F12: labwc has no setting of its own against
/// switching to another console.
const NO_CONSOLE_KEYS: &str = "srvrkeys:none";

fn is_kiosk() -> bool {
    std::env::var_os(KIOSK_ENV).is_some_and(|s| !s.is_empty())
}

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
    // Before labwc starts: jantar-session looks whether it is there.
    crate::qt::sync(&config.theme);
    match write(&config, &shipped, &dir, is_kiosk()) {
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
    match write(config, &shipped, &dir, is_kiosk()) {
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

/// Where to write it instead (tests: a nested labwc must not touch the session's files).
const DIR_ENV: &str = "JANTAR_LABWC_DIR";

fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(DIR_ENV).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty())?;
    Some(PathBuf::from(runtime).join("jantar/labwc"))
}

/// The files written, not linked.
const WRITTEN: [&str; 3] = ["rc.xml", "environment", "themerc-override"];

/// Write `dir` from `shipped` and `config`; true when a written file changed.
fn write(config: &Config, shipped: &Path, dir: &Path, kiosk: bool) -> io::Result<bool> {
    let template = fs::read_to_string(shipped.join("rc.xml"))?;
    let (rc, environment) = if kiosk {
        (
            render_kiosk_rc(&template, config),
            render_kiosk_environment(config),
        )
    } else {
        (render_rc(&template, config), render_environment(config))
    };
    fs::create_dir_all(dir)?;
    let mut changed = replace(&dir.join("rc.xml"), &rc)?;
    changed |= replace(&dir.join("environment"), &environment)?;
    changed |= replace(&dir.join("themerc-override"), &render_themerc(config))?;
    let shipped = fs::canonicalize(shipped)?;
    for entry in fs::read_dir(&shipped)? {
        let entry = entry?;
        let name = entry.file_name();
        if WRITTEN.iter().any(|w| name == *w) {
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

/// The shipped `rc.xml` with the keyboard settings and the shortcuts. The generated
/// bindings come first in `<keyboard>`: a binding of the shipped file with the same key
/// comes later and wins (the test configuration's quake key runs a build).
fn render_rc(template: &str, config: &Config) -> String {
    let mut bindings = keybinds(config);
    bindings.push_str(&desktop_keybinds(&config.desktops));
    let mut rc = fill_rc(template, config, &bindings);
    if let Some(at) = rc.find("</labwc_config>") {
        rc.insert_str(at, &desktops_section(&config.desktops));
        rc.insert_str(at, &regions_section(&config.windows));
    }
    rc
}

/// The kiosk's `rc.xml`: the keyboard, mouse and window settings, no shortcuts and desktops.
fn render_kiosk_rc(template: &str, config: &Config) -> String {
    fill_rc(template, config, "")
}

/// `template` with the settings both sessions share and `bindings` in `<keyboard>`.
fn fill_rc(template: &str, config: &Config, bindings: &str) -> String {
    let mut rc = template.to_owned();
    let k = &config.keyboard;
    let mut settings = format!(
        "<keyboard>\n    <numlock>{}</numlock>\n    <repeatDelay>{}</repeatDelay>\n    <repeatRate>{}</repeatRate>\n",
        if k.numlock { "on" } else { "off" },
        k.repeat_delay.get(),
        k.repeat_rate.get(),
    );
    settings.push_str(bindings);
    if let Some(at) = rc.find("<keyboard>") {
        // The newline after <keyboard> is part of the replacement.
        let end = at + "<keyboard>".len() + usize::from(rc[at + "<keyboard>".len()..].starts_with('\n'));
        rc.replace_range(at..end, &settings);
    }
    let theme = theme_section(&config.windows);
    match (rc.find("<theme>"), rc.find("</theme>")) {
        (Some(start), Some(end)) if start < end => {
            rc.replace_range(start..end + "</theme>".len(), &theme);
        }
        _ => {
            if let Some(at) = rc.find("<keyboard>") {
                rc.insert_str(at, &format!("{theme}\n  "));
            }
        }
    }
    if let Some(at) = rc.find("</labwc_config>") {
        rc.insert_str(at, &libinput_section(&config.input));
        rc.insert_str(at, &magnifier_section(&config.accessibility.magnifier));
    }
    rc
}

/// `<magnifier>`; -1 is the whole screen. Every step adds a half (labwc's own fifth takes
/// many presses, and zooming in from off starts at a single step).
fn magnifier_section(m: &jantar_config::Magnifier) -> String {
    let side = if m.full_screen {
        "-1".to_owned()
    } else {
        m.size.get().to_string()
    };
    format!(
        "  <magnifier>\n    <width>{side}</width>\n    <height>{side}</height>\n    \
         <initScale>{:.2}</initScale>\n    <increment>0.5</increment>\n  </magnifier>\n",
        f64::from(m.zoom.get()) / 100.0
    )
}

/// `<libinput>`: mice ("non-touch") and touchpads. Touchscreens and tablets keep libinput's
/// defaults.
fn libinput_section(input: &jantar_config::Input) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let accel = |b: bool| if b { "adaptive" } else { "flat" };
    let m = &input.mouse;
    let t = &input.touchpad;
    format!(
        "  <libinput>\n    <device category=\"non-touch\">\n      <leftHanded>{lh}</leftHanded>\n      \
         <pointerSpeed>{:.2}</pointerSpeed>\n      <accelProfile>{}</accelProfile>\n      \
         <naturalScroll>{}</naturalScroll>\n      <scrollFactor>{:.2}</scrollFactor>\n    </device>\n    \
         <device category=\"touchpad\">\n      <leftHanded>{lh}</leftHanded>\n      \
         <pointerSpeed>{:.2}</pointerSpeed>\n      <accelProfile>{}</accelProfile>\n      <tap>{}</tap>\n      \
         <naturalScroll>{}</naturalScroll>\n      <disableWhileTyping>{}</disableWhileTyping>\n      \
         <scrollFactor>{:.2}</scrollFactor>\n    </device>\n  </libinput>\n",
        m.speed.get(),
        accel(m.acceleration),
        yes(m.natural_scroll),
        m.scroll_speed.get(),
        t.speed.get(),
        accel(t.acceleration),
        yes(t.tap),
        yes(t.natural_scroll),
        yes(t.disable_while_typing),
        t.scroll_speed.get(),
        lh = yes(input.left_handed),
    )
}

/// `<theme>` of `rc.xml`: the installed theme chosen in `[windows]`, corners and shadows.
fn theme_section(w: &Windows) -> String {
    let mut s = String::from("<theme>\n");
    if !w.follows_theme() && w.theme != WINDOWS_THEME_LABWC {
        s.push_str(&format!("    <name>{}</name>\n", xml_escape(&w.theme)));
    }
    s.push_str(&format!(
        "    <cornerRadius>{}</cornerRadius>\n    <dropShadows>{}</dropShadows>\n  </theme>",
        w.corner_radius.get(),
        if w.shadows { "yes" } else { "no" },
    ));
    s
}

/// `themerc-override`: the title's place, and with the `"jantar"` theme the colors of title
/// bars, borders, labwc's menus and window switcher, made from `[theme]` like the shell's own
/// menus (background, text, accent).
fn render_themerc(config: &Config) -> String {
    let w = &config.windows;
    let justify = match w.title_align {
        TitleAlign::Left => "left",
        TitleAlign::Center => "center",
        TitleAlign::Right => "right",
    };
    let mut s = format!(
        "# Written by jantar-shell from [windows] and [theme] of jantar.toml.\n\
         window.label.text.justify: {justify}\n"
    );
    if !w.follows_theme() {
        return s;
    }
    let t = &config.theme;
    let (bg, fg, accent) = (t.background, t.foreground, t.accent);
    let title = mix(bg, fg, 0.07);
    let dim = mix(fg, bg, 0.45);
    let line = mix(bg, fg, 0.18);
    let edge = mix(bg, accent, 0.63);
    let on_accent = t.on_accent();
    let soft_accent = mix(bg, accent, 0.22);
    // High contrast: the window in use has a border that is seen.
    let contrast = t.scheme == jantar_config::Scheme::Contrast;
    let (border, edge) = if contrast { ("3", accent) } else { ("1", edge) };
    let lines: [(&str, String); 53] = [
        ("border.width", border.into()),
        ("padding.height", "4".into()),
        ("window.titlebar.padding.width", "6".into()),
        ("window.titlebar.padding.height", "0".into()),
        ("window.button.width", "28".into()),
        ("window.button.height", "26".into()),
        ("window.button.spacing", "2".into()),
        ("window.button.hover.bg.corner-radius", "6".into()),
        ("window.active.title.bg", "Solid".into()),
        ("window.inactive.title.bg", "Solid".into()),
        ("window.active.title.bg.color", hex(title)),
        ("window.inactive.title.bg.color", hex(bg)),
        ("window.active.border.color", hex(edge)),
        ("window.inactive.border.color", hex(line)),
        ("window.active.label.text.color", hex(fg)),
        ("window.inactive.label.text.color", hex(dim)),
        ("window.active.button.unpressed.image.color", hex(fg)),
        ("window.inactive.button.unpressed.image.color", hex(dim)),
        ("window.active.indicator.toggled-keybind.color", hex(accent)),
        ("window.active.shadow.size", "18".into()),
        ("window.inactive.shadow.size", "10".into()),
        ("window.active.shadow.color", "#00000060".into()),
        ("window.inactive.shadow.color", "#00000030".into()),
        ("menu.border.width", "1".into()),
        ("menu.border.color", hex(edge)),
        ("menu.overlap.x", "0".into()),
        ("menu.overlap.y", "0".into()),
        ("menu.width.min", "180".into()),
        ("menu.width.max", "360".into()),
        ("menu.items.padding.x", "12".into()),
        ("menu.items.padding.y", "6".into()),
        ("menu.items.bg.color", hex(bg)),
        ("menu.items.text.color", hex(fg)),
        ("menu.items.active.bg.color", hex(accent)),
        ("menu.items.active.text.color", hex(on_accent)),
        ("menu.separator.width", "1".into()),
        ("menu.separator.padding.width", "6".into()),
        ("menu.separator.padding.height", "4".into()),
        ("menu.separator.color", hex(line)),
        ("menu.title.bg.color", hex(title)),
        ("menu.title.text.color", hex(fg)),
        ("osd.bg.color", hex(bg)),
        ("osd.border.color", hex(edge)),
        ("osd.border.width", "1".into()),
        ("osd.label.text.color", hex(fg)),
        (
            "osd.window-switcher.style-classic.item.active.bg.color",
            hex(soft_accent),
        ),
        (
            "osd.window-switcher.style-classic.item.active.border.color",
            hex(accent),
        ),
        // Where a dragged window will go. Filled or outlined: labwc's choice by the renderer.
        ("snapping.overlay.region.bg.color", format!("{}50", hex(accent))),
        ("snapping.overlay.edge.bg.color", format!("{}50", hex(accent))),
        ("snapping.overlay.region.border.width", "3".into()),
        ("snapping.overlay.edge.border.width", "3".into()),
        ("snapping.overlay.region.border.color", hex(accent)),
        ("snapping.overlay.edge.border.color", hex(accent)),
    ];
    for (key, value) in lines {
        s.push_str(&format!("{key}: {value}\n"));
    }
    s
}

/// `a` moved toward `b` by `amount` (0 to 1), opaque.
fn mix(a: Color, b: Color, amount: f32) -> Color {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * amount).round() as u8;
    Color::rgb(m(a.r, b.r), m(a.g, b.g), m(a.b, b.b))
}

/// `#rrggbb` (labwc 0.7 reads no other form of an opaque color).
fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// What labwc does for an action of `[keys]` (`jantar_config::KEY_ACTIONS`).
fn action_xml(id: &str) -> Option<&'static str> {
    Some(match id {
        "terminal" => r#"<action name="Execute" command="jantar-term" />"#,
        "menu" => r#"<action name="ShowMenu" menu="root-menu" atCursor="no" />"#,
        "run" => r#"<action name="Execute" command="jantar-shell msg run" />"#,
        "files" => r#"<action name="Execute" command="xdg-open ." />"#,
        "lock" => r#"<action name="Execute" command="jantar-shell msg lock" />"#,
        "screenshot" => r#"<action name="Execute" command="jantar-shell msg screenshot" />"#,
        "screenshot-area" => r#"<action name="Execute" command="jantar-shell msg screenshot-area" />"#,
        "reload" => {
            r#"<action name="Execute" command="jantar-shell msg reload" /><action name="Reconfigure" />"#
        }
        "next-window" => r#"<action name="NextWindow" />"#,
        "previous-window" => r#"<action name="PreviousWindow" />"#,
        "close" => r#"<action name="Close" />"#,
        "maximize" => r#"<action name="ToggleMaximize" />"#,
        "window-menu" => r#"<action name="ShowMenu" menu="client-menu" atCursor="no" />"#,
        "snap-left" => r#"<action name="SnapToEdge" direction="left" combine="yes" />"#,
        "snap-right" => r#"<action name="SnapToEdge" direction="right" combine="yes" />"#,
        "snap-up" => r#"<action name="SnapToEdge" direction="up" combine="yes" />"#,
        "snap-down" => r#"<action name="SnapToEdge" direction="down" combine="yes" />"#,
        "magnifier" => r#"<action name="ToggleMagnify" />"#,
        "zoom-in" => r#"<action name="ZoomIn" />"#,
        "zoom-out" => r#"<action name="ZoomOut" />"#,
        "speech" => r#"<action name="Execute" command="jantar-shell msg speech-toggle" />"#,
        "speak-status" => r#"<action name="Execute" command="jantar-shell msg speak-status" />"#,
        _ => return None,
    })
}

/// The bindings of `[keys]`, the quake key and `[[keys.custom]]` (key values are checked
/// when jantar.toml is read: letters, digits, `_` and `-`, nothing to escape).
fn keybinds(config: &Config) -> String {
    let (keys, quake) = (&config.keys, config.term.quake.key.as_str());
    let mut out = String::from("    <!-- Shortcuts ([keys] in jantar.toml). -->\n");
    for (id, key) in keys.actions() {
        let action = action_xml(id)
            .map(str::to_owned)
            .or_else(|| zone_xml(id, &config.windows));
        if let (Some(key), Some(action)) = (key, action) {
            out.push_str(&format!(
                "    <keybind key=\"{}\">{action}</keybind>\n",
                key.as_str()
            ));
        }
    }
    // The terminal sliding down from the top; works over full-screen windows too.
    out.push_str(&format!(
        "    <keybind key=\"{quake}\" overrideInhibition=\"yes\"><action name=\"Execute\" command=\"jantar-term --toggle\" /></keybind>\n"
    ));
    for c in &keys.custom {
        out.push_str(&format!(
            "    <keybind key=\"{}\"><action name=\"Execute\" command=\"{}\" /></keybind>\n",
            c.key.as_str(),
            xml_escape(&c.command)
        ));
    }
    out
}

/// The zones of `[windows] zones`.
fn zones(w: &Windows) -> impl Iterator<Item = &'static Zone> {
    // By the known sets: one named twice in the file counts once.
    let on = ZoneSet::ALL.into_iter().filter(|s| w.zones.contains(s));
    on.flat_map(|s| s.zones())
}

/// The action of `[keys]` that moves the window to a zone; none while its set is off.
fn zone_xml(id: &str, w: &Windows) -> Option<String> {
    let (name, _) = zones(w).find(|(name, _)| *name == id)?;
    Some(format!(r#"<action name="SnapToRegion" region="{name}" />"#))
}

/// labwc's `<regions>`.
fn regions_section(w: &Windows) -> String {
    let list: String = zones(w)
        .map(|(name, [x, y, width, height])| {
            format!(
                "    <region name=\"{name}\" x=\"{x}%\" y=\"{y}%\" width=\"{width}%\" height=\"{height}%\" />\n"
            )
        })
        .collect();
    if list.is_empty() {
        return list;
    }
    format!("  <regions>\n{list}  </regions>\n")
}

/// labwc's `<desktops>`: every desktop named, by its own name or its number.
fn desktops_section(d: &Desktops) -> String {
    let mut out = format!(
        "  <desktops>\n    <popupTime>{}</popupTime>\n    <names>\n",
        if d.popup { 1000 } else { 0 }
    );
    for i in 0..d.count.get() as usize {
        let number = (i + 1).to_string();
        let name = d.name(i).unwrap_or(&number);
        out.push_str(&format!("      <name>{}</name>\n", xml_escape(name)));
    }
    out.push_str("    </names>\n  </desktops>\n");
    out
}

/// Keys of `[desktops] keys`: go to desktop n, with Shift take the focused window along
/// (`follow`: the window stays focused, so the shell sees it on the new desktop); with Alt
/// the previous / next one.
fn desktop_keybinds(d: &Desktops) -> String {
    let count = d.count.get();
    if count < 2 {
        return String::new();
    }
    let keys: Vec<(String, String)> = match d.keys {
        DesktopKeys::Off => return String::new(),
        DesktopKeys::Ctrl => (1..=count.min(12))
            .map(|n| (format!("C-F{n}"), format!("C-S-F{n}")))
            .collect(),
        DesktopKeys::Super => (1..=count.min(10))
            .map(|n| (format!("W-{}", n % 10), format!("W-S-{}", n % 10)))
            .collect(),
    };
    let mut out = String::from("    <!-- Virtual desktops ([desktops] in jantar.toml). -->\n");
    let bind = |out: &mut String, key: &str, action: &str, to: &str| {
        let follow = if action == "SendToDesktop" {
            " follow=\"yes\""
        } else {
            ""
        };
        out.push_str(&format!(
            "    <keybind key=\"{key}\"><action name=\"{action}\" to=\"{to}\"{follow} wrap=\"yes\" /></keybind>\n"
        ));
    };
    for (n, (go, send)) in (1..).zip(&keys) {
        bind(&mut out, go, "GoToDesktop", &n.to_string());
        bind(&mut out, send, "SendToDesktop", &n.to_string());
    }
    for (key, to) in [("Left", "left"), ("Right", "right")] {
        bind(&mut out, &format!("C-A-{key}"), "GoToDesktop", to);
        bind(&mut out, &format!("C-A-S-{key}"), "SendToDesktop", to);
    }
    out
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// The cursor theme of `[cursor]` if it is installed (else labwc and the programs keep
/// their own default).
pub fn cursor_theme(config: &Config) -> Option<&str> {
    let name = config.cursor.theme.as_str();
    jantar_xdg::dirs::cursor_theme_installed(name).then_some(name)
}

/// labwc's `environment`: the xkb settings and the cursor. Unset xkb settings are the
/// system's, which jantar-session keeps in `JANTAR_SYSTEM_XKB_*` (labwc expands `$VARIABLE`).
fn render_environment(config: &Config) -> String {
    environment_text(config, cursor_theme(config))
}

/// [`render_environment`] without the keys that switch to another console.
fn render_kiosk_environment(config: &Config) -> String {
    let mut text = render_environment(config);
    let key = "XKB_DEFAULT_OPTIONS=";
    if let Some(start) = text.find(key) {
        let end = text[start..].find('\n').map_or(text.len(), |n| start + n);
        text.insert_str(end, &format!(",{NO_CONSOLE_KEYS}"));
    }
    text
}

fn environment_text(config: &Config, cursor_theme: Option<&str>) -> String {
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
    let mut text = format!(
        "# Written by jantar-shell from jantar.toml ([keyboard], [cursor]); changes here are lost.\n\
         XKB_DEFAULT_LAYOUT={layout}\n\
         XKB_DEFAULT_VARIANT={variant}\n\
         XKB_DEFAULT_OPTIONS={}\n",
        value(k.options.as_str(), "JANTAR_SYSTEM_XKB_OPTIONS"),
    );
    // Without a theme, "default" (what libXcursor takes when none is set): a line left
    // out would keep the theme labwc already has.
    text.push_str(&format!("XCURSOR_THEME={}\n", cursor_theme.unwrap_or("default")));
    text.push_str(&format!("XCURSOR_SIZE={}\n", config.cursor.size.get()));
    text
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
    fn zones_are_labwc_regions() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert_eq!(rc.matches("<region ").count(), 9);
        assert!(rc.contains(r#"<region name="third-center" x="33%" y="0%" width="34%" height="100%" />"#));
        assert!(rc.contains(r#"<keybind key="W-C-Left"><action name="SnapToRegion" region="third-left" />"#));
        // A set that is off has neither zones nor keys.
        let rc = render_rc(
            SHIPPED,
            &config("version = 1\n[windows]\nzones = [\"quarters\", \"quarters\"]\n"),
        );
        assert_eq!(rc.matches("<region ").count(), 4);
        assert!(!rc.contains("SnapToRegion"));
        let rc = render_rc(SHIPPED, &config("version = 1\n[windows]\nzones = []\n"));
        assert!(!rc.contains("<region"));
        assert!(!render_kiosk_rc(SHIPPED, &Config::default()).contains("<region"));
    }

    #[test]
    fn defaults_keep_f12_and_turn_numlock_on() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert!(rc.contains("<keybind key=\"F12\" overrideInhibition=\"yes\">"));
        assert!(rc.contains("<numlock>on</numlock>"));
        assert!(rc.contains("<repeatDelay>600</repeatDelay>"));
        assert_eq!(rc.matches("<keyboard>").count(), 1);
        // Every default shortcut is there, and labwc's own defaults are not loaded.
        for (id, key) in jantar_config::KEY_ACTIONS {
            let action = action_xml(id).is_some() || zone_xml(id, &Windows::default()).is_some();
            assert!(action, "{id}");
            assert!(rc.contains(&format!("<keybind key=\"{key}\">")), "{id}");
        }
        assert!(rc.contains("<keybind key=\"A-F4\"><action name=\"Close\" />"));
        assert!(!rc.contains("<default />"));
        assert!(rc.contains("XF86_AudioMute"));
        // The settings stay before the bindings.
        assert!(rc.find("<repeatRate>") < rc.find("<keybind"));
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
    fn shortcuts_follow_keys() {
        let rc = render_rc(
            SHIPPED,
            &config(
                "[keys]\nterminal = \"C-A-t\"\nclose = \"\"\n\
                 [[keys.custom]]\nkey = \"W-f\"\ncommand = \"sh -c 'a && b'\"\n",
            ),
        );
        assert!(rc.contains("<keybind key=\"C-A-t\"><action name=\"Execute\" command=\"jantar-term\" />"));
        assert!(!rc.contains("\"W-Return\""));
        assert!(!rc.contains("name=\"Close\""));
        assert!(rc.contains(
            "<keybind key=\"W-f\"><action name=\"Execute\" command=\"sh -c &apos;a &amp;&amp; b&apos;\" />"
        ));
    }

    #[test]
    fn mice_and_touchpads() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert!(rc.contains("<device category=\"non-touch\">"));
        assert!(rc.contains("<tap>yes</tap>"));
        assert!(rc.contains("<disableWhileTyping>yes</disableWhileTyping>"));
        assert!(rc.contains("<accelProfile>adaptive</accelProfile>"));
        assert!(
            rc.trim_end().ends_with("</libinput>\n</labwc_config>")
                || rc.trim_end().ends_with("</labwc_config>")
        );
        let rc = render_rc(
            SHIPPED,
            &config(
                "[input]\nleft_handed = true\n[input.mouse]\nspeed = -0.5\nacceleration = false\n\
                 [input.touchpad]\ntap = false\nnatural_scroll = true\nscroll_speed = 2.0\n",
            ),
        );
        assert!(rc.contains("<pointerSpeed>-0.50</pointerSpeed>"));
        assert!(rc.contains("<accelProfile>flat</accelProfile>"));
        assert!(rc.contains("<leftHanded>yes</leftHanded>"));
        assert!(rc.contains("<tap>no</tap>"));
        assert!(rc.contains("<naturalScroll>yes</naturalScroll>"));
        assert!(rc.contains("<scrollFactor>2.00</scrollFactor>"));
        assert!(jantar_config::parse("[input.mouse]\nspeed = 2.0\n").is_err());
    }

    #[test]
    fn the_magnifier_and_high_contrast() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert!(rc.contains("<width>400</width>") && rc.contains("<initScale>2.00</initScale>"));
        assert!(rc.contains("<keybind key=\"W-m\"><action name=\"ToggleMagnify\" /></keybind>"));
        let full = config("[accessibility.magnifier]\nfull_screen = true\nzoom = 350\n");
        let rc = render_rc(SHIPPED, &full);
        assert!(rc.contains("<height>-1</height>") && rc.contains("<initScale>3.50</initScale>"));
        assert!(render_themerc(&Config::default()).contains("border.width: 1\n"));
        let look = render_themerc(&config("[accessibility]\nhigh_contrast = true\n"));
        assert!(look.contains("\nborder.width: 3\n"));
        assert!(look.contains("window.active.border.color: #ffd800\n"));
    }

    #[test]
    fn desktops_and_their_keys() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert!(rc.contains("<popupTime>1000</popupTime>"));
        assert!(rc.contains("<name>1</name>"));
        assert!(rc.contains("<name>4</name>"));
        assert!(!rc.contains("<name>5</name>"));
        assert!(rc.contains("<keybind key=\"C-F4\"><action name=\"GoToDesktop\" to=\"4\""));
        assert!(
            rc.contains("<keybind key=\"C-S-F2\"><action name=\"SendToDesktop\" to=\"2\" follow=\"yes\"")
        );
        assert!(rc.contains("<keybind key=\"C-A-Right\"><action name=\"GoToDesktop\" to=\"right\""));
        assert!(!rc.contains("\"C-F5\""));
        // The bindings are inside <keyboard>, the desktops inside <labwc_config>.
        let keyboard_end = rc.find("</keyboard>").unwrap_or(0);
        assert!(rc.find("\"C-F1\"").is_some_and(|at| at < keyboard_end));
        assert!(rc.find("<desktops>").is_some_and(|at| at > keyboard_end));
        assert!(rc.trim_end().ends_with("</labwc_config>"));

        let rc = render_rc(
            SHIPPED,
            &config("[desktops]\ncount = 10\nnames = [\"Praca & <dom>\"]\nkeys = \"super\"\npopup = false\n"),
        );
        assert!(rc.contains("<name>Praca &amp; &lt;dom&gt;</name>"));
        assert!(rc.contains("<name>2</name>"));
        assert!(rc.contains("<popupTime>0</popupTime>"));
        assert!(rc.contains("<keybind key=\"W-1\">"));
        assert!(rc.contains("<keybind key=\"W-0\"><action name=\"GoToDesktop\" to=\"10\""));
        assert!(rc.contains("<keybind key=\"W-S-0\">"));
        assert!(!rc.contains("\"C-F1\""));

        let rc = render_rc(SHIPPED, &config("[desktops]\nkeys = \"off\"\n"));
        assert!(!rc.contains("GoToDesktop"));
        assert!(rc.contains("<name>4</name>"));
        let rc = render_rc(SHIPPED, &config("[desktops]\ncount = 1\n"));
        assert!(!rc.contains("GoToDesktop"));
    }

    #[test]
    fn windows_theme() {
        let rc = render_rc(SHIPPED, &Config::default());
        assert_eq!(rc.matches("<theme>").count(), 1);
        assert!(rc.contains("<cornerRadius>8</cornerRadius>"));
        assert!(rc.contains("<dropShadows>yes</dropShadows>"));
        assert!(!rc.contains("<theme>\n    <name>"));
        let themerc = render_themerc(&Config::default());
        assert!(themerc.contains("window.label.text.justify: center\n"));
        // The light scheme: its background, and white text on the blue accent.
        assert!(themerc.contains("menu.items.bg.color: #f2f2f0\n"));
        assert!(themerc.contains("menu.items.active.bg.color: #1f6fc4\n"));
        assert!(themerc.contains("menu.items.active.text.color: #f2f2f0\n"));

        let c = config(
            "[windows]\ntheme = \"Nord<\"\ncorner_radius = 0\nshadows = false\ntitle_align = \"left\"\n",
        );
        let rc = render_rc(SHIPPED, &c);
        assert!(rc.contains("<name>Nord&lt;</name>"));
        assert!(rc.contains("<cornerRadius>0</cornerRadius>"));
        assert!(rc.contains("<dropShadows>no</dropShadows>"));
        let themerc = render_themerc(&c);
        assert!(themerc.contains("justify: left\n"));
        assert!(!themerc.contains("color"));
        assert!(
            !render_rc(SHIPPED, &config("[windows]\ntheme = \"labwc\"\n")).contains("<theme>\n    <name>")
        );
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
    fn the_kiosk_has_no_shortcuts() {
        const KIOSK: &str = include_str!("../../../dist/labwc-kiosk/rc.xml");
        let c = config("[keyboard]\nnumlock = false\n[[keys.custom]]\nkey = \"W-f\"\ncommand = \"foot\"\n");
        let rc = render_kiosk_rc(KIOSK, &c);
        // One binding that does nothing: with none labwc loads its own (Alt+F4, a terminal...).
        assert_eq!(rc.matches("<keybind ").count(), 1);
        assert!(rc.contains("<mousebind "));
        assert!(!rc.contains("Execute"));
        assert!(!rc.contains("ShowMenu"));
        assert!(!rc.contains("<desktops>"));
        // The keyboard and the mouse still follow jantar.toml.
        assert!(rc.contains("<numlock>off</numlock>"));
        assert!(rc.contains("<libinput>"));
        assert_eq!(rc.matches("<keyboard>").count(), 1);
    }

    #[test]
    fn the_kiosk_cannot_switch_consoles() {
        let env = render_kiosk_environment(&Config::default());
        assert!(env.contains("XKB_DEFAULT_OPTIONS=$JANTAR_SYSTEM_XKB_OPTIONS,srvrkeys:none\n"));
        let env = render_kiosk_environment(&config("[keyboard]\noptions = \"caps:escape\"\n"));
        assert!(env.contains("XKB_DEFAULT_OPTIONS=caps:escape,srvrkeys:none\n"));
        assert!(!render_environment(&Config::default()).contains("srvrkeys"));
    }

    #[test]
    fn environment_has_the_cursor() {
        let c = config("[cursor]\ntheme = \"Adwaita\"\nsize = 32\n");
        let env = environment_text(&c, Some("Adwaita"));
        assert!(env.contains("XCURSOR_THEME=Adwaita\n"));
        assert!(env.contains("XCURSOR_SIZE=32\n"));
        // No theme (or one that is not installed): the default one; the size stays.
        let env = environment_text(&Config::default(), None);
        assert!(env.contains("XCURSOR_THEME=default\n"));
        assert!(env.contains("XCURSOR_SIZE=24\n"));
        assert!(jantar_config::parse("[cursor]\ntheme = \"a\\nb\"\n").is_err());
        assert!(jantar_config::parse("[cursor]\ntheme = \"../x\"\n").is_err());
        assert!(jantar_config::parse("[cursor]\nsize = 8\n").is_err());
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
        assert!(write(&c, &shipped, &out, false)?);
        assert!(!write(&c, &shipped, &out, false)?);
        assert_eq!(fs::read_to_string(out.join("menu.xml"))?, "<menu/>");
        assert!(write(
            &config("[keyboard]\nnumlock = false\n"),
            &shipped,
            &out,
            false
        )?);
        assert!(write(
            &config("[theme]\nscheme = \"dark\"\n"),
            &shipped,
            &out,
            false
        )?);
        assert!(fs::read_to_string(out.join("themerc-override"))?.contains("#232529"));
        fs::remove_dir_all(&root)
    }
}
