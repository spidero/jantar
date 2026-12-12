//! `jantar-shell plugin ...`: the plugin catalog from a terminal (the settings' "Plugins"
//! page does the same).

use std::process::ExitCode;

use jantar_xdg::catalog::{self, Catalog, Origin};

const USAGE: &str =
    "usage: jantar-shell plugin list | available | install NAME... | update [NAME...] | remove NAME...";

pub fn main(args: &[String]) -> ExitCode {
    let (command, names) = match args.split_first() {
        Some((c, rest)) => (c.as_str(), rest),
        None => ("list", &[][..]),
    };
    let result = match command {
        "list" if names.is_empty() => list(),
        "available" if names.is_empty() => available(),
        "install" if !names.is_empty() => install(names, false),
        "update" => install(names, true),
        "remove" if !names.is_empty() => remove(names),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn lang() -> String {
    jantar_config::Lang::detect().code().to_owned()
}

fn list() -> Result<(), String> {
    for p in catalog::installed() {
        let origin = match &p.origin {
            Origin::Catalog(v) => format!("catalog {v}"),
            Origin::Own => "own".to_owned(),
            Origin::System => "system".to_owned(),
        };
        println!("{:<20} {:<16} {}", p.name, origin, p.path.display());
    }
    Ok(())
}

fn available() -> Result<(), String> {
    let index = Catalog::new().index()?;
    let installed = catalog::installed();
    let lang = lang();
    for e in &index.plugins {
        let state = match installed.iter().find(|p| p.name == e.name).map(|p| &p.origin) {
            Some(Origin::Catalog(v)) if *v == e.version => "installed",
            Some(Origin::Catalog(_)) => "update",
            // The user's own plugin of this name: installing is refused.
            Some(Origin::Own) => "taken",
            // A system plugin: the user's copy takes its place.
            Some(Origin::System) => "system",
            None => "",
        };
        println!(
            "{:<20} {:<10} {:<10} {}",
            e.name,
            e.version,
            state,
            catalog::text(&e.title, &lang)
        );
    }
    Ok(())
}

/// Install `names`, or with `update` bring them (all from the catalog when none are named)
/// to the catalog's version.
fn install(names: &[String], update: bool) -> Result<(), String> {
    let catalog = Catalog::new();
    let index = catalog.index()?;
    let installed = catalog::installed();
    let from_catalog = |n: &str| {
        installed
            .iter()
            .find(|p| p.name == n)
            .and_then(|p| match &p.origin {
                Origin::Catalog(v) => Some(v.clone()),
                _ => None,
            })
    };
    let wanted: Vec<String> = if update && names.is_empty() {
        installed
            .iter()
            .filter(|p| matches!(p.origin, Origin::Catalog(_)))
            .map(|p| p.name.clone())
            .collect()
    } else {
        names.to_vec()
    };
    let mut failed = false;
    let mut changed = false;
    for name in &wanted {
        let Some(entry) = index.get(name) else {
            eprintln!("{name}: not in the catalog");
            failed = true;
            continue;
        };
        let have = from_catalog(name);
        if have.as_deref() == Some(entry.version.as_str()) {
            println!("{name} {}: up to date", entry.version);
            continue;
        }
        if update && have.is_none() {
            eprintln!("{name}: not installed from the catalog");
            failed = true;
            continue;
        }
        match catalog.install(entry) {
            Ok(path) => {
                println!("{name} {}: installed in {}", entry.version, path.display());
                let missing = entry.missing();
                if !missing.is_empty() {
                    println!(
                        "  it needs programs that are not installed: {}",
                        missing.join(", ")
                    );
                }
                changed = true;
            }
            Err(e) => {
                eprintln!("{name}: {e}");
                failed = true;
            }
        }
    }
    if changed {
        tell_shell();
    }
    if failed {
        Err("some plugins were not installed".into())
    } else {
        Ok(())
    }
}

fn remove(names: &[String]) -> Result<(), String> {
    let mut failed = false;
    for name in names {
        match catalog::remove(name) {
            Ok(()) => println!("{name}: removed"),
            Err(e) => {
                eprintln!("{e}");
                failed = true;
            }
        }
    }
    tell_shell();
    if failed {
        Err("some plugins were not removed".into())
    } else {
        Ok(())
    }
}

/// A running shell loads the changed plugins at once.
fn tell_shell() {
    if let Err(e) = crate::ipc::send("plugins") {
        log::debug!("no running jantar-shell to tell: {e}");
    }
}
