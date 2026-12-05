//! Show which icon each file of a directory gets: `cargo run --example icons [DIR] [SIZE]`.

use std::path::PathBuf;

use jantar_xdg::{entry::DesktopEntry, icons, mime::MimeDb};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().map_or_else(|| PathBuf::from("."), PathBuf::from);
    let size: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(48);
    let lang = std::env::var("LANG").unwrap_or_default();
    let t = std::time::Instant::now();
    let mut theme = icons::Icons::new();
    let db = MimeDb::load();
    println!(
        "theme {} ({} ms to load)",
        icons::current_theme(),
        t.elapsed().as_millis()
    );
    for name in ["computer", "user-trash", "user-trash-full", "folder"] {
        println!("{name}: {:?}", theme.lookup(name, size, 1));
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let t = std::time::Instant::now();
        let (label, names) = match DesktopEntry::load(&path, &lang) {
            Some(d) => (
                d.name.clone(),
                vec![d.icon.clone(), "application-x-executable".into()],
            ),
            None => (
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                db.icon_names(&path),
            ),
        };
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let found = theme.lookup_any(&refs, size, 1);
        let rendered = found.as_deref().and_then(|p| icons::render(p, size)).is_some();
        println!(
            "{label}: {names:?} -> {found:?} rendered={rendered} ({} µs)",
            t.elapsed().as_micros()
        );
    }
}
