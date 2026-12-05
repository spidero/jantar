//! List the applications a menu would show, by category, and search them.
//!
//!   cargo run -p jantar-xdg --example apps [query]

use jantar_xdg::apps::{self, Category};

fn main() {
    let lang = std::env::var("LANG").unwrap_or_default();
    let t = std::time::Instant::now();
    let list = apps::scan(&lang);
    println!("{} applications in {} ms", list.len(), t.elapsed().as_millis());
    if let Some(q) = std::env::args().nth(1) {
        for a in apps::search(&list, &q).iter().take(10) {
            println!("  {} ({})", a.entry.name, a.id);
        }
        return;
    }
    for c in Category::ALL {
        let names: Vec<&str> = list
            .iter()
            .filter(|a| a.category == c)
            .map(|a| a.entry.name.as_str())
            .collect();
        if !names.is_empty() {
            println!("{c:?} ({}): {}", names.len(), names.join(", "));
        }
    }
}
