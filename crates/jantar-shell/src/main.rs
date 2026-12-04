//! jantar-shell entry point. The Wayland part comes in stage 1 (see the project plan).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--check-config") => check_config(args.get(1).map(PathBuf::from)),
        Some("--version") | None => {
            println!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("unknown argument: {other}\nusage: jantar-shell [--check-config [PATH]] [--version]");
            ExitCode::from(2)
        }
    }
}

/// Validate a configuration file and print errors/warnings; exit code 1 on error.
fn check_config(path: Option<PathBuf>) -> ExitCode {
    let Some(path) = path.or_else(jantar_config::default_path) else {
        eprintln!("cannot determine the config path (HOME not set)");
        return ExitCode::FAILURE;
    };
    match jantar_config::load(&path) {
        Ok(loaded) => {
            for w in &loaded.warnings {
                eprintln!("warning: {w}");
            }
            println!("{}: OK", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert!(!env!("CARGO_PKG_VERSION").is_empty());
    }
}
