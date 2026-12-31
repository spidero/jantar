//! Amber (jantar-amber): a simple two-panel file manager for Jantar (in the spirit of Total Commander).
//!
//! `jantar-amber [--single] [PATH [PATH2]]` — PATH may be a folder, a `file://` URI or
//! `trash:///` (the Trash). Without paths: the current folder and the home folder. The
//! Trash alone opens in one panel.

mod app;
mod archive;
mod compare;
mod dialog;
mod dnd;
mod draw;
mod dup;
mod encoding;
mod heap;
mod keys;
mod menu;
mod ops;
mod panel;
mod pathbar;
mod perms;
mod plugins;
mod query;
mod quick;
mod rename;
mod select;
mod servers;
mod split;
mod state;
mod sums;
mod sync;
mod thumbs;
mod tr;
mod viewer;
mod watch;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: jantar-amber [--single] [--no-remember] [PATH|file://URI|trash:/// [PATH2]]";

/// A command line path: (folder, is the Trash).
fn parse_path(arg: &str) -> (PathBuf, bool) {
    if arg.starts_with("trash:") {
        return (PathBuf::new(), true);
    }
    let path = match arg.strip_prefix("file://") {
        Some(rest) => PathBuf::from(percent_decode(rest)),
        None => PathBuf::from(arg),
    };
    let path = std::path::absolute(&path).unwrap_or(path);
    // A file: its folder.
    if path.is_file()
        && let Some(parent) = path.parent()
    {
        return (parent.to_path_buf(), false);
    }
    (path, false)
}

/// Decode %XX escapes of a file URI path.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn main() -> ExitCode {
    jantar_config::logger::init();
    heap::fix_mmap_threshold();
    let mut single = false;
    let mut remember = true;
    let mut paths = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("jantar-amber {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--single" | "-1" => single = true,
            // Another window (a server's): its folders are not kept for the next start.
            "--no-remember" => remember = false,
            a if a.starts_with('-') && a.len() > 1 => {
                eprintln!("jantar-amber: unknown option {a}\n{USAGE}");
                return ExitCode::from(2);
            }
            a => paths.push(parse_path(a)),
        }
    }
    if paths.len() > 2 {
        eprintln!("jantar-amber: at most two paths\n{USAGE}");
        return ExitCode::from(2);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.clone());
    // The Trash alone: one panel (there is nothing to copy into it).
    if let [(_, true)] = paths.as_slice() {
        single = true;
    }
    let given = !paths.is_empty();
    let mut iter = paths.into_iter();
    let first = iter.next().unwrap_or((cwd, false));
    let second = iter.next().unwrap_or((home, false));
    let start = app::Start {
        dirs: [first.0, second.0],
        trash: [first.1, second.1],
        single,
        given,
        remember,
    };
    match app::run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jantar-amber: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        assert_eq!(percent_decode("/home/a%20b/%C5%BC"), "/home/a b/ż");
        assert_eq!(percent_decode("/x%2"), "/x%2");
        assert!(parse_path("trash:///").1);
        assert_eq!(parse_path("file:///tmp").0, PathBuf::from("/tmp"));
    }
}
