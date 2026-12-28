use std::time::Duration;

use super::*;

fn ok(text: &str) -> Loaded {
    match parse(text) {
        Ok(l) => l,
        Err(e) => panic!("expected success, got: {e}"),
    }
}

fn err(text: &str) -> ConfigError {
    match parse(text) {
        Ok(_) => panic!("expected an error for:\n{text}"),
        Err(e) => e,
    }
}

#[test]
fn empty_file_gives_defaults() {
    let l = ok("");
    assert_eq!(l.config, Config::default());
    assert!(l.warnings.is_empty());
}

#[test]
fn example_file_matches_defaults() {
    let l = ok(include_str!("../jantar.example.toml"));
    assert_eq!(l.config, Config::default());
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
}

#[test]
fn partial_section_keeps_other_defaults() {
    let l = ok("[panel]\nedge = \"left\"\nsize = 56\n");
    assert_eq!(l.config.panel.edge, Edge::Left);
    assert_eq!(l.config.panel.size.get(), 56);
    assert_eq!(l.config.panel.opacity, Panel::default().opacity);
    assert_eq!(l.config.theme, Theme::default());
}

#[test]
fn unknown_key_is_error_with_line() {
    let e = err("[panel]\nedge = \"top\"\nsiez = 30\n");
    assert_eq!(e.line, Some(3));
    assert!(e.message.contains("siez"), "{}", e.message);
    assert_eq!(e.source_line.as_deref(), Some("siez = 30"));
}

#[test]
fn unknown_section_is_error() {
    let e = err("[pannel]\nsize = 30\n");
    assert_eq!(e.line, Some(1));
}

#[test]
fn wrong_enum_value_is_error() {
    let e = err("[panel]\nedge = \"middle\"\n");
    assert_eq!(e.line, Some(2));
    assert!(e.message.contains("middle"), "{}", e.message);
}

#[test]
fn out_of_range_values_are_errors() {
    for (text, line) in [
        ("[panel]\nopacity = 1.5\n", 2),
        ("[panel]\nsize = 4\n", 2),
        ("[desktop]\nicon_size = 1000\n", 2),
        ("[panel]\nmagnify = { scale = 5.0 }\n", 2),
    ] {
        let e = err(text);
        assert_eq!(e.line, Some(line), "{text}: {e}");
        assert!(e.message.contains("out of range"), "{text}: {}", e.message);
    }
}

#[test]
fn wrong_type_is_error() {
    let e = err("[panel]\nsize = \"big\"\n");
    assert_eq!(e.line, Some(2));
}

#[test]
fn syntax_error_has_position() {
    let e = err("[panel\nsize = 30\n");
    assert_eq!(e.line, Some(1));
    assert!(e.column.is_some());
}

#[test]
fn colors() {
    let l = ok("[theme]\naccent = \"#ff8000\"\nbackground = \"#00000080\"\n");
    assert_eq!(l.config.theme.accent, Color::rgb(255, 128, 0));
    assert_eq!(l.config.theme.background.a, 0x80);
    for bad in ["\"ff8000\"", "\"#ff80\"", "\"#gg8000\""] {
        let e = err(&format!("[theme]\naccent = {bad}\n"));
        assert!(e.message.contains("invalid color"), "{bad}: {}", e.message);
    }
}

#[test]
fn schemes() {
    let l = ok("[theme]\nscheme = \"light\"\n");
    assert_eq!(l.config.theme.scheme, Scheme::Light);
    assert_eq!(l.config.theme.background, Scheme::Light.colors()[1]);
    // A color set in [theme] replaces the scheme's.
    let l = ok("[theme]\nscheme = \"dark\"\naccent = \"#ff0000\"\n");
    assert_eq!(l.config.theme.accent, Color::rgb(255, 0, 0));
    assert_eq!(l.config.theme.foreground, Scheme::Dark.colors()[2]);
    let e = err("[theme]\nscheme = \"pink\"\n");
    assert_eq!(e.line, Some(2), "{}", e.message);
    let e = err("[theme]\ncolour = \"#ffffff\"\n");
    assert!(e.message.contains("colour"), "{}", e.message);
}

#[test]
fn time_formats() {
    let l = ok("[panel.widget.clock]\nformat = \"%a %d.%m  %H:%M:%-S\"\n");
    assert_eq!(l.config.panel.widget.clock.format.as_str(), "%a %d.%m  %H:%M:%-S");
    for bad in ["\"%E\"", "\"\"", "\"%H:%\""] {
        let e = err(&format!("[panel.widget.clock]\nformat = {bad}\n"));
        assert_eq!(e.line, Some(2), "{bad}");
        assert!(e.message.contains("time format"), "{bad}: {}", e.message);
    }
    err("[panel.widget.clock]\ntooltip = \"%E\"\n");
}

#[test]
fn lengths() {
    let len = |v: &str| ok(&format!("[panel]\nlength = {v}\n")).config.panel.length;
    assert_eq!(len("\"50%\""), Length::Percent(50.0));
    assert_eq!(len("\"800px\""), Length::Px(800));
    assert_eq!(len("640"), Length::Px(640));
    for bad in ["\"150%\"", "\"0%\"", "0", "-5", "\"wide\""] {
        err(&format!("[panel]\nlength = {bad}\n"));
    }
}

#[test]
fn intervals() {
    let iv = |v: &str| ok(&format!("[wallpaper.slideshow]\ninterval = \"{v}\"\n")).config;
    assert_eq!(iv("30s").wallpaper.slideshow.interval.0, Duration::from_secs(30));
    assert_eq!(iv("2h").wallpaper.slideshow.interval.0, Duration::from_secs(7200));
    for bad in ["0s", "10", "m", "5 days"] {
        err(&format!("[wallpaper.slideshow]\ninterval = \"{bad}\"\n"));
    }
}

#[test]
fn outputs() {
    let out = |v: &str| ok(&format!("[panel]\noutputs = {v}\n")).config.panel.outputs;
    assert_eq!(out("\"all\""), Outputs::All);
    assert_eq!(out("[\"DP-1\"]"), Outputs::Named(vec!["DP-1".into()]));
    err("[panel]\noutputs = \"some\"\n");
    err("[panel]\noutputs = []\n");
}

#[test]
fn unknown_widget_is_warning_not_error() {
    // "weather" may be a plugin; "my weather" cannot be one.
    let l = ok("[panel]\nwidgets = [\"clock\", \"weather\", \"my weather\"]\n");
    assert_eq!(l.warnings.len(), 1);
    assert!(l.warnings[0].contains("my weather"));
}

#[test]
fn absolute_path_is_warning() {
    let l = ok("[wallpaper]\nimage = \"/home/someone/a.jpg\"\n");
    assert_eq!(l.warnings.len(), 1);
    assert!(l.warnings[0].contains("wallpaper.image"));
}

#[test]
fn plugins_section_is_free_form() {
    let l = ok("[plugins.weather]\ncity = \"Ustrzyki\"\nunits = 1\n");
    let w = l.config.plugins.get("weather").and_then(|v| v.as_table());
    assert_eq!(
        w.and_then(|t| t.get("city")).and_then(|v| v.as_str()),
        Some("Ustrzyki")
    );
}

#[test]
fn unsupported_version() {
    let e = err("version = 2\n");
    assert!(e.message.contains("version 2"), "{}", e.message);
}

#[test]
fn missing_file_gives_defaults() {
    let l = load(Path::new("/nonexistent/jantar/jantar.toml")).ok();
    assert_eq!(l.map(|l| l.config), Some(Config::default()));
}

#[test]
fn error_display_contains_location_and_source() {
    let e = err("[panel]\nopacity = 2.0\n").with_path(Path::new("/x/jantar.toml"));
    let s = e.to_string();
    assert!(s.starts_with("/x/jantar.toml:2:"), "{s}");
    assert!(s.contains("opacity = 2.0"), "{s}");
}

#[test]
fn resolve_paths() {
    let dir = Path::new("/cfg/jantar");
    assert_eq!(resolve_path("", dir), None);
    assert_eq!(
        resolve_path("walls/a.jpg", dir),
        Some(PathBuf::from("/cfg/jantar/walls/a.jpg"))
    );
    if let Some(home) = home_dir() {
        assert_eq!(resolve_path("~/Obrazy", dir), Some(home.join("Obrazy")));
    }
}

#[test]
fn user_dirs_pictures() {
    let home = Path::new("/home/u");
    let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Obrazy\"\n";
    assert_eq!(
        user_dir(text, "XDG_PICTURES_DIR", home),
        Some(PathBuf::from("/home/u/Obrazy"))
    );
    let abs = "XDG_PICTURES_DIR=\"/data/pics\"";
    assert_eq!(
        user_dir(abs, "XDG_PICTURES_DIR", home),
        Some(PathBuf::from("/data/pics"))
    );
    assert_eq!(
        user_dir("XDG_PICTURES_DIR=\"$HOME/\"", "XDG_PICTURES_DIR", home),
        None
    );
    assert_eq!(
        user_dir("XDG_PICTURES_DIRX=\"$HOME/a\"", "XDG_PICTURES_DIR", home),
        None
    );
}

#[test]
fn wallpaper_files_follow_links_to_files_only() {
    let dir = std::env::temp_dir().join(format!("jantar-config-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub.jpg")).expect("mkdir");
    std::fs::write(dir.join("a.jpg"), b"x").expect("write");
    std::fs::write(dir.join("notes.txt"), b"x").expect("write");
    std::os::unix::fs::symlink(dir.join("a.jpg"), dir.join("link.png")).expect("symlink");
    std::os::unix::fs::symlink(dir.join("sub.jpg"), dir.join("dirlink.jpg")).expect("symlink");
    std::os::unix::fs::symlink(dir.join("gone.jpg"), dir.join("broken.webp")).expect("symlink");
    let names: Vec<String> = crate::wallpaper_files(&dir)
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(names, ["a.jpg", "link.png"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn values_write_back_as_they_parse() {
    for text in ["#3a2c1e", "#01020304"] {
        let c = Color::try_from(text.to_string()).expect("color");
        assert_eq!(c.to_string(), text);
    }
    for (text, shown) in [("600s", "10m"), ("2h", "2h"), ("90s", "90s"), ("120m", "2h")] {
        let i = Interval::try_from(text.to_string()).expect("interval");
        assert_eq!(i.to_string(), shown);
    }
    for f in [Fit::Fill, Fit::Fit, Fit::Center, Fit::Tile] {
        let text = format!("version = 1\n[wallpaper]\nfit = \"{}\"\n", f.as_str());
        assert_eq!(parse(&text).expect("valid").config.wallpaper.fit, f);
    }
    for m in [WallpaperMode::Single, WallpaperMode::Slideshow] {
        let text = format!("version = 1\n[wallpaper]\nmode = \"{}\"\n", m.as_str());
        assert_eq!(parse(&text).expect("valid").config.wallpaper.mode, m);
    }
    for t in [Transition::Crossfade, Transition::None] {
        let text = format!(
            "version = 1\n[wallpaper.slideshow]\ntransition = \"{}\"\n",
            t.as_str()
        );
        assert_eq!(
            parse(&text).expect("valid").config.wallpaper.slideshow.transition,
            t
        );
    }
}

#[test]
fn portable_paths() {
    let home = Some(Path::new("/home/u"));
    assert_eq!(
        super::portable_path_in(Path::new("/home/u/Obrazy/Tapety"), home),
        "~/Obrazy/Tapety"
    );
    assert_eq!(super::portable_path_in(Path::new("/home/u"), home), "~");
    assert_eq!(
        super::portable_path_in(Path::new("/home/uu/x"), home),
        "/home/uu/x"
    );
    assert_eq!(super::portable_path_in(Path::new("/srv/x"), None), "/srv/x");
}

#[test]
fn display_layout() {
    let text = "version = 1\n\n[[display]]\nmake = \"BNQ\"\nmodel = \"BenQ G2420HD\"\nserial = \"X1\"\nposition = [1920, 0]\n\n[[display]]\nname = \"HEADLESS-1\"\nposition = [0, 0]\n";
    let c = parse(text).expect("valid").config;
    assert_eq!(c.displays.len(), 2);
    assert_eq!(c.displays[0].position, [1920, 0]);
    assert!(c.displays[0].matches("DP-1", "BNQ", "BenQ G2420HD", "X1"));
    assert!(!c.displays[0].matches("DP-1", "BNQ", "BenQ G2420HD", "X2"));
    assert!(c.displays[1].matches("HEADLESS-1", "", "", ""));
    assert!(!c.displays[1].matches("HEADLESS-2", "", "", ""));
}

#[test]
fn profiles_fit_exact_sets() {
    let text = r#"
version = 1
[[display]]
name = "LOOSE"
[[profile]]
name = "laptop"
[[profile.display]]
name = "eDP-1"
scale = 1.5
[[profile]]
name = "docked"
[[profile.display]]
name = "eDP-1"
position = [1920, 0]
[[profile.display]]
make = "DEL"
model = "U2414"
serial = "S1"
primary = true
"#;
    let c = parse(text).expect("valid").config;
    let seen = |name, make, model, serial: Option<&'static str>, description| Seen {
        name,
        make,
        model,
        serial,
        description,
    };
    let laptop = seen("eDP-1", "", "", Some(""), "");
    let dell = seen("DP-1", "DEL", "U2414", Some("S1"), "");
    assert_eq!(c.layout_for(&[laptop]).0.map(|p| p.name.as_str()), Some("laptop"));
    assert_eq!(
        c.layout_for(&[dell, laptop]).0.map(|p| p.name.as_str()),
        Some("docked")
    );
    // Another set: the loose list.
    let other = seen("HDMI-A-1", "X", "Y", Some("Z"), "");
    let (p, loose) = c.layout_for(&[laptop, other]);
    assert!(p.is_none());
    assert_eq!(loose[0].name, "LOOSE");
    // Through wl_output: no serial, the description has it.
    let dell_out = seen("DP-1", "DEL", "U2414", None, "DEL U2414 S1 (DP-1)");
    let laptop_out = seen("eDP-1", "", "", None, "");
    assert_eq!(
        c.layout_for(&[laptop_out, dell_out]).0.map(|p| p.name.as_str()),
        Some("docked")
    );
}

#[test]
fn display_modes_and_problems() {
    assert_eq!(parse_mode("1920x1080@60"), Some((1920, 1080, 60_000)));
    assert_eq!(parse_mode("1920x1080@59.94"), Some((1920, 1080, 59_940)));
    assert_eq!(parse_mode("1280x1024"), Some((1280, 1024, 0)));
    assert_eq!(parse_mode("1280"), None);
    assert_eq!(parse_mode("0x10"), None);
    let text = "version = 1\n[[display]]\nname = \"DP-1\"\nmode = \"big\"\nrotation = 45\n";
    let l = parse(text).expect("valid");
    assert_eq!(l.warnings.len(), 1, "{:?}", l.warnings);
    assert!(l.config.displays[0].enabled, "enabled by default");

    let main = DisplayLayout {
        make: "BNQ".into(),
        model: "BenQ G2420HD".into(),
        serial: "LCA04627SL0".into(),
        primary: true,
        ..DisplayLayout::default()
    };
    let desc = "BNQ BenQ G2420HD LCA04627SL0 (DP-1 via HDMI)";
    assert!(main.matches_output("DP-1", "BNQ", "BenQ G2420HD", desc));
    assert!(!main.matches_output("DP-2", "BNQ", "BenQ G2420HD", "BNQ BenQ G2420HD OTHER (DP-2)"));
    // No serial: two of one model are told apart by the connector.
    let a = DisplayLayout {
        make: "DEL".into(),
        model: "U2414".into(),
        name: "DP-1".into(),
        ..DisplayLayout::default()
    };
    assert!(a.matches("DP-1", "DEL", "U2414", ""));
    assert!(!a.matches("DP-2", "DEL", "U2414", ""));
    assert!(!a.matches_output("DP-2", "DEL", "U2414", "DEL U2414 (DP-2)"));
}

#[test]
fn text_on_the_accent_stays_readable() {
    let mut theme = ok("[theme]\nscheme = \"light\"\naccent = \"#ffd800\"\n")
        .config
        .theme;
    // Light background on yellow would be unreadable: dark text instead.
    assert_eq!(theme.on_accent(), theme.foreground);
    theme.accent = Color::rgb(0x1f, 0x6f, 0xc4);
    assert_eq!(theme.on_accent(), theme.background);
    assert!(Color::rgb(0, 0, 0).contrast(Color::rgb(255, 255, 255)) > 20.9);
}

#[test]
fn term_schemes() {
    // The default and the built-in ones.
    let d = ok("");
    assert_eq!(d.config.term.colors, "standard");
    assert_eq!(d.config.term_scheme().background, d.config.theme.background);
    let n = ok("[term]\ncolors = \"nord\"\n");
    assert_eq!(n.config.term_scheme().name, "Nord");
    assert!(n.warnings.is_empty(), "{:?}", n.warnings);
    // One's own scheme, chosen by its id.
    let own = "[term]\ncolors = \"mine\"\n[term.schemes.mine]\nname = \"Mine\"\n\
               foreground = \"#ffffff\"\nbackground = \"#101010\"\n\
               palette = [\"#000000\", \"#aa0000\", \"#00aa00\", \"#aaaa00\", \"#0000aa\", \"#aa00aa\", \
               \"#00aaaa\", \"#aaaaaa\", \"#555555\", \"#ff5555\", \"#55ff55\", \"#ffff55\", \"#5555ff\", \
               \"#ff55ff\", \"#55ffff\", \"#ffffff\"]\n";
    let l = ok(own);
    let s = l.config.term_scheme();
    assert_eq!(
        (s.name.as_str(), s.background),
        ("Mine", Color::rgb(0x10, 0x10, 0x10))
    );
    assert_eq!(s.cursor(), s.foreground);
    assert_eq!(
        l.config.term_scheme_ids().last().map(String::as_str),
        Some("mine")
    );
    // An unknown name: a warning and the default scheme.
    let u = ok("[term]\ncolors = \"pink\"\n");
    assert!(u.warnings.iter().any(|w| w.contains("pink")), "{:?}", u.warnings);
    assert_eq!(u.config.term_scheme().name, "Desktop scheme");
    // A palette must have all 16 colors.
    let short = own.replace(", \"#ffffff\"]", "]");
    err(&short);
    // An own scheme cannot take a built-in name.
    let shadow = own.replace("mine", "nord");
    let w = ok(&shadow);
    assert!(
        w.warnings.iter().any(|w| w.contains("built-in")),
        "{:?}",
        w.warnings
    );
    assert_eq!(w.config.term_scheme().name, "Nord");
}

#[test]
fn own_term_scheme_is_written_and_removed() {
    let path = std::path::Path::new("/nonexistent/jantar.toml");
    let mut doc =
        edit::ConfigDoc::from_text(path, "version = 1\n\n[term]\nfont_size = 15\n").expect("parses");
    let theme = Theme::default();
    let mut mine = builtin_term_scheme("dracula", &theme).expect("built in");
    mine.name = "Mój \"ciemny\"".into();
    mine.border = Some(Color::rgb(1, 2, 3));
    doc.set_term_scheme("moj-1", Some(&mine));
    doc.set(&["term", "colors"], "moj-1");
    let config = doc.config().expect("valid");
    assert_eq!(config.term_scheme(), mine);
    assert_eq!(config.term.font_size.get(), 15);
    let text = doc.text();
    assert!(text.contains("[term.schemes.moj-1]"), "{text}");
    assert!(!text.contains("[term.schemes]\n"), "{text}");
    doc.set_term_scheme("moj-1", None);
    doc.set(&["term", "colors"], "standard");
    let text = doc.text();
    assert!(!text.contains("schemes"), "{text}");
    assert_eq!(doc.config().expect("valid").term.schemes.len(), 0);
}

#[test]
fn wallpaper_mode_of_older_files() {
    // A 0.3 file that names an image but no mode keeps its picture.
    let old = ok("[wallpaper]\nimage = \"~/Obrazy/x.jpg\"\n");
    assert_eq!(old.config.wallpaper.mode, WallpaperMode::Single);
    // Without an image the slideshow is the default; a written mode always wins.
    assert_eq!(ok("").config.wallpaper.mode, WallpaperMode::Slideshow);
    let set = ok("[wallpaper]\nmode = \"slideshow\"\nimage = \"~/x.jpg\"\n");
    assert_eq!(set.config.wallpaper.mode, WallpaperMode::Slideshow);
    // Unknown keys are still errors.
    err("[wallpaper]\nmodes = \"single\"\n");
}

#[test]
fn a_monitor_with_its_own_wallpaper() {
    let l = ok(
        "[wallpaper]\nfit = \"fill\"\n\n[wallpaper.monitors.HDMI-A-1]\nimage = \"~/a.jpg\"\n\n\
                [wallpaper.monitors.DP-2]\nimage = \"~/b.png\"\nfit = \"center\"\n\n\
                [wallpaper.monitors.DP-3]\nfit = \"tile\"\n",
    );
    let w = &l.config.wallpaper;
    let pick = |name| w.own(name).map(|o| (o.mode, o.image, o.fit));
    assert_eq!(
        pick("HDMI-A-1"),
        Some((WallpaperMode::Single, "~/a.jpg".into(), Fit::Fill))
    );
    assert_eq!(
        pick("DP-2"),
        Some((WallpaperMode::Single, "~/b.png".into(), Fit::Center))
    );
    // Without a picture or mode it follows the others, as does a monitor not named.
    assert_eq!(w.own("DP-3"), None);
    assert_eq!(w.own("eDP-1"), None);
    assert_eq!(*w.for_output("eDP-1"), *w);
    err("[wallpaper.monitors.DP-1]\npicture = \"x.jpg\"\n");
}

#[test]
fn a_monitor_with_its_own_mode() {
    let l = ok(
        "[wallpaper]\nmode = \"single\"\nimage = \"~/a.jpg\"\ncolor = \"#112233\"\n\n\
                [wallpaper.slideshow]\ninterval = \"5m\"\n\n\
                [wallpaper.monitors.DP-1]\nmode = \"slideshow\"\n\n\
                [wallpaper.monitors.DP-1.slideshow]\nset = \"bieszczady\"\n\n\
                [wallpaper.monitors.DP-2]\nmode = \"gradient\"\ncolor = \"#445566\"\n",
    );
    let w = &l.config.wallpaper;
    let dp1 = w.own("DP-1").expect("own slideshow");
    assert_eq!(dp1.mode, WallpaperMode::Slideshow);
    assert_eq!(dp1.color, w.color);
    // Its own slideshow table replaces the common one as a whole.
    assert_eq!(dp1.slideshow.set, "bieszczady");
    assert_eq!(dp1.slideshow.interval, Slideshow::default().interval);
    let dp2 = w.own("DP-2").expect("own gradient");
    assert_eq!(dp2.mode, WallpaperMode::Gradient);
    assert_eq!(dp2.color.to_string(), "#445566");
    assert_eq!(dp2.gradient, w.gradient);
    assert!(dp2.monitors.is_empty());
    err("[wallpaper.monitors.DP-1]\nmode = \"video\"\n");
}

#[test]
fn kiosk() {
    assert_eq!(Config::default().kiosk.command, "");
    let l = ok("[kiosk]\ncommand = \"firefox --kiosk https://example.org\"\n");
    assert_eq!(l.config.kiosk.command, "firefox --kiosk https://example.org");
    let l = ok("[kiosk]\nurl = \"example.org\"\nrestart_after = 5\n");
    assert!(l.config.kiosk.private && !l.config.kiosk.enabled);
    assert_eq!(l.config.kiosk.restart_after.get(), 5);
    err("[kiosk]\nrestart_after = -1\n");
    err("[kiosk]\naddress = \"https://example.org\"\n");
}

#[test]
fn screenshot() {
    let d = Config::default();
    assert_eq!(d.screenshot.editor, ScreenshotEditor::Builtin);
    let l = ok("[screenshot]\neditor = \"command\"\ncommand = \"flameshot gui\"\n");
    assert_eq!(l.config.screenshot.editor, ScreenshotEditor::Command);
    assert_eq!(l.config.screenshot.command, "flameshot gui");
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    assert_eq!(
        ok("[screenshot]\neditor = \"none\"\n").config.screenshot.editor,
        ScreenshotEditor::None
    );
    // A program without its command: reported, the built-in editor is used.
    assert_eq!(ok("[screenshot]\neditor = \"command\"\n").warnings.len(), 1);
    err("[screenshot]\neditor = \"gimp\"\n");
}

#[test]
fn screensaver() {
    let d = Config::default();
    // The picture shows first, the screens go off later.
    assert!(d.screensaver.after.get() < d.power.screen_off_after.get());
    assert_eq!(d.screensaver.animation, ScreensaverAnimation::None);
    let l = ok("[screensaver]\nafter = 0\ndim = 0.8\nclock = false\nanimation = \"drift\"\n");
    let s = &l.config.screensaver;
    assert_eq!(s.after.get(), 0);
    assert!((s.dim.get() - 0.8).abs() < 1e-6);
    assert!(!s.clock);
    assert_eq!(s.animation, ScreensaverAnimation::Drift);
    let l = ok("[screensaver]\nanimation = \"falling-sand\"\n");
    assert_eq!(
        l.config.screensaver.animation,
        ScreensaverAnimation::Plugin("falling-sand".into())
    );
    err("[screensaver]\ndim = 1.5\n");
    err("[screensaver]\nanimation = \"../fireworks\"\n");
    // The default panels: the clock and the weather; the old switch hides the clock.
    let names: Vec<_> = d
        .screensaver
        .shown_panels()
        .map(|(_, p)| p.panel.as_str())
        .collect();
    assert_eq!(names, ["clock", "weather"]);
    let names: Vec<_> = s.shown_panels().map(|(_, p)| p.panel.as_str()).collect();
    assert_eq!(names, ["weather"]);
    let l = ok("[[screensaver.panels]]\npanel = \"calendar\"\nx = 0.9\nsize = \"small\"\n");
    let p = &l.config.screensaver.panels;
    assert_eq!(p.len(), 1);
    assert_eq!(
        (p[0].x.get(), p[0].y.get(), p[0].size),
        (0.9, 0.5, TileSize::Small)
    );
    assert!(
        ok("[screensaver]\npanels = []\n")
            .config
            .screensaver
            .panels
            .is_empty()
    );
    err("[[screensaver.panels]]\npanel = \"clock\"\nx = 1.5\n");
    err("[[screensaver.panels]]\npanel = \"clock\"\nwhere = 1\n");
}

#[test]
fn keyboard_and_quake_key() {
    let l = ok(
        "[keyboard]\nlayout = \"pl,us\"\noptions = \"grp:alt_shift_toggle\"\nnumlock = false\n\
                [term.quake]\nkey = \"C-A-grave\"\n",
    );
    assert_eq!(l.config.keyboard.layout.as_str(), "pl,us");
    assert!(!l.config.keyboard.numlock);
    assert_eq!(l.config.term.quake.key.as_str(), "C-A-grave");
    assert!(Config::default().keyboard.numlock);
    assert_eq!(Config::default().term.quake.key.as_str(), "F12");
    for bad in ["", "X-F12", "W-", "F12\"/>", "W-<a>"] {
        assert!(
            crate::parse(&format!("[term.quake]\nkey = \"{bad}\"\n")).is_err(),
            "{bad}"
        );
    }
    assert!(crate::parse("[keyboard]\nlayout = \"pl\\\" x\"\n").is_err());
}

#[test]
fn gradient_wallpaper() {
    let l = ok(
        "[wallpaper]\nmode = \"gradient\"\n\n[wallpaper.gradient]\ncolors = [\"#000000\", \"#ff8800\", \"#ffffff\"]\nkind = \"radial\"\nangle = 90\n",
    );
    let w = &l.config.wallpaper;
    assert_eq!(w.mode, WallpaperMode::Gradient);
    assert_eq!(w.gradient.colors.as_slice().len(), 3);
    assert_eq!(w.gradient.kind, crate::GradientKind::Radial);
    assert_eq!(w.gradient.angle.get(), 90);
    assert!(crate::parse("[wallpaper.gradient]\ncolors = [\"#000000\"]\n").is_err());
    assert!(crate::parse("[wallpaper.gradient]\nangle = 360\n").is_err());
}

#[test]
fn virtual_desktops() {
    let d = Config::default().desktops;
    assert_eq!(d.count.get(), 4);
    assert_eq!(d.keys, crate::DesktopKeys::Ctrl);
    assert_eq!(d.name(0), None);
    assert_eq!(
        Config::default().panel.widget.tasklist.desktop,
        crate::TaskDesktops::Current
    );
    let l =
        ok("[desktops]\ncount = 6\nnames = [\"Praca\", \"\", \" Sieć \"]\nkeys = \"super\"\npopup = false\n");
    let d = &l.config.desktops;
    assert_eq!(d.count.get(), 6);
    assert_eq!(d.keys, crate::DesktopKeys::Super);
    assert_eq!(d.name(0), Some("Praca"));
    assert_eq!(d.name(1), None);
    assert_eq!(d.name(2), Some("Sieć"));
    assert_eq!(d.name(5), None);
    assert!(!d.popup);
    for bad in ["count = 0", "count = 13", "keys = \"alt\"", "names = [\"a\\tb\"]"] {
        assert!(crate::parse(&format!("[desktops]\n{bad}\n")).is_err(), "{bad}");
    }
    assert!(crate::parse(&format!("[desktops]\nnames = [\"{}\"]\n", "x".repeat(33))).is_err());
}

#[test]
fn keys_and_custom_keys() {
    let d = Config::default().keys;
    assert_eq!(d.get("terminal").map(KeyCombo::as_str), Some("W-Return"));
    assert_eq!(d.actions().count(), KEY_ACTIONS.len());
    let l = ok("[keys]\nterminal = \"C-A-t\"\nclose = \"\"\n\
         [[keys.custom]]\nkey = \"W-f\"\ncommand = \"firefox --new-window\"\nname = \"Firefox\"\n");
    let k = &l.config.keys;
    assert_eq!(k.get("terminal").map(KeyCombo::as_str), Some("C-A-t"));
    assert_eq!(k.get("close"), None);
    assert_eq!(k.get("lock").map(KeyCombo::as_str), Some("W-l"));
    assert_eq!(k.custom.len(), 1);
    assert_eq!(k.custom[0].command, "firefox --new-window");
    for bad in [
        "[keys]\nterminl = \"W-t\"\n",
        "[keys]\nterminal = \"W-<\"\n",
        "[keys]\nterminal = 5\n",
        "[[keys.custom]]\nkey = \"W-f\"\ncommand = \" \"\n",
        "[[keys.custom]]\nkey = \"W-f\"\n",
        "[[keys.custom]]\nkey = \"W-f\"\ncommand = \"x\"\nicon = \"y\"\n",
    ] {
        assert!(crate::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(
        KeyCombo::try_from("S-W-R".to_owned()).map(|k| k.normalized()),
        Ok("W-S-r".to_owned())
    );
    assert_eq!(KeyCombo::new_unchecked("F12").normalized(), "F12");
}

#[test]
fn a_default_key_does_not_take_a_chosen_one() {
    let k = ok("[keys]\nfiles = \"W-M\"\n[[keys.custom]]\nkey = \"W-minus\"\ncommand = \"x\"\n")
        .config
        .keys;
    assert_eq!(k.get("files").map(KeyCombo::as_str), Some("W-M"));
    assert_eq!((k.get("magnifier"), k.get("zoom-out")), (None, None));
    assert_eq!(k.get("zoom-in").map(KeyCombo::as_str), Some("W-equal"));
    // Chosen twice: both stay, the settings show the clash.
    let k = ok("[keys]\nfiles = \"W-m\"\nmagnifier = \"W-m\"\n").config.keys;
    assert!(k.get("files").is_some() && k.get("magnifier").is_some());
}

#[test]
fn removed_from_an_inline_table_too() {
    let path = std::env::temp_dir().join(format!("jantar-inline-{}.toml", std::process::id()));
    let text = "accessibility = { high_contrast = true, speech = true }\n[theme]\nscheme = \"dark\"\n";
    let mut doc = edit::ConfigDoc::from_text(&path, text).expect("doc");
    let c = doc
        .change(|d| d.remove(&["accessibility", "high_contrast"]))
        .expect("valid");
    assert!(!c.accessibility.high_contrast && c.accessibility.speech);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn custom_keys_are_written_and_removed() {
    let path = std::env::temp_dir().join(format!("jantar-keys-{}.toml", std::process::id()));
    let mut doc = edit::ConfigDoc::from_text(&path, "[keys]\nlock = \"W-x\"\n").expect("doc");
    let custom = vec![CustomKey {
        key: KeyCombo::new_unchecked("W-f"),
        command: "firefox".into(),
        name: String::new(),
    }];
    let c = doc.change(|d| d.set_custom_keys(&custom)).expect("valid");
    assert_eq!(c.keys.custom, custom);
    assert_eq!(c.keys.get("lock").map(KeyCombo::as_str), Some("W-x"));
    let c = doc.change(|d| d.set_custom_keys(&[])).expect("valid");
    assert!(c.keys.custom.is_empty());
    assert!(!doc.text().contains("custom"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn new_tile_ids_are_unique() {
    let mut tiles = Vec::new();
    for _ in 0..50 {
        let id = new_tile_id(&tiles);
        assert!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{id}"
        );
        assert!(tiles.iter().all(|t: &Tile| t.id.as_deref() != Some(id.as_str())));
        tiles.push(Tile {
            plugin: "notes".into(),
            id: Some(id),
            output: None,
            x: 0,
            y: 0,
            size: TileSize::default(),
        });
    }
    assert_eq!(base36(0), "0");
    assert_eq!(base36(36 * 36 + 35), "10z");
}

#[test]
fn amber_section() {
    let c = ok("").config;
    assert_eq!(c.amber, Amber::default());
    assert!(c.amber.confirm_trash && c.amber.remember && !c.amber.single);
    let c = ok("[amber]\nsingle = true\nhidden = true\nsort = \"date\"\nsort_reverse = true\nfont_size = 12\nconfirm_trash = false\nremember = false\nfavourites = [\"~/Dokumenty\", \"/mnt\"]\n").config;
    assert_eq!(c.amber.favourites, ["~/Dokumenty", "/mnt"]);
    let servers = ok("[amber]\nservers = [\"sftp://ola@nas/srv\", \"smb://nas/foto\"]\n").config;
    assert_eq!(servers.amber.servers, ["sftp://ola@nas/srv", "smb://nas/foto"]);
    assert!(c.amber.single && c.amber.hidden && c.amber.sort_reverse);
    assert_eq!(c.amber.sort, AmberSort::Date);
    assert_eq!(c.amber.font_size.get(), 12);
    assert!(!c.amber.confirm_trash && !c.amber.remember);
    err("[amber]\nsort = \"colour\"\n");
    err("[amber]\nfont_size = 100\n");
    err("[amber]\npanels = 1\n");
}

#[test]
fn amber_archivers() {
    let c = ok("").config;
    assert_eq!(c.amber.archivers.sevenzip, "7z");
    let c = ok("[amber.archivers]\nsevenzip = \"~/bin/7zz\"\nrar = \"\"\n").config;
    assert_eq!(c.amber.archivers.sevenzip, "~/bin/7zz");
    assert_eq!(c.amber.archivers.unrar, "unrar");
    assert_eq!(c.amber.archivers.rar, "");
    err("[amber.archivers]\nzip = \"zip\"\n");
    // A path that is not there is not found; a missing program by name neither.
    assert!(find_program("/nonexistent/7z", &["7z"]).is_none());
    assert!(find_program("no-such-program-jantar", &["x"]).is_none());
    // sh is everywhere: found by name and by path.
    let sh = find_program("sh", &["sh"]).expect("sh in PATH");
    assert_eq!(find_program(&sh.display().to_string(), &[]), Some(sh));
}

#[test]
fn accessibility_lies_over_the_theme() {
    let look = "[theme]\nscheme = \"jantar\"\naccent = \"#112233\"\nfont_size = 14\n";
    let l = ok(&format!(
        "{look}[accessibility]\nhigh_contrast = true\ntext_scale = 150\n"
    ));
    let t = &l.config.theme;
    assert_eq!(t.scheme, Scheme::Contrast);
    assert_eq!([t.accent, t.background, t.foreground], Scheme::Contrast.colors());
    assert_eq!(t.font_size.get(), 21);
    // Without it the chosen look is as it was.
    let l = ok(look);
    assert_eq!(l.config.theme.scheme, Scheme::Jantar);
    assert_eq!(l.config.theme.font_size.get(), 14);
    let l = ok("[theme]\nfont_size = 72\n[accessibility]\ntext_scale = 200\n");
    assert_eq!(l.config.theme.font_size.get(), 72);
    for bad in [
        "text_scale = 50",
        "speech_rate = 101",
        "[accessibility.magnifier]\nzoom = 100",
    ] {
        assert!(
            crate::parse(&format!("[accessibility]\n{bad}\n")).is_err(),
            "{bad}"
        );
    }
}
