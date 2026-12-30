//! Checksums of a file (File > Checksums…): counted in a thread, compared with the one
//! pasted or found beside the file (`name.sha256`, `SHA256SUMS`).

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::Digest;

/// Each kind's name and the length of its sum in hexadecimal digits.
pub const KINDS: [(&str, usize); 4] = [("MD5", 32), ("SHA-1", 40), ("SHA-256", 64), ("SHA-512", 128)];

/// SHA-256 in [`KINDS`]: the one to copy.
pub const SHA256: usize = 2;

/// A list of sums longer than this is not read.
const MAX_LIST: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sums {
    /// In the order of [`KINDS`], in lower case.
    pub all: [String; 4],
    /// The sum a file beside it gives.
    pub expected: Option<String>,
}

/// Read `path` in a thread; `send` gets how much is read about ten times a second, then
/// the sums. Setting `stop` ends it early, without the last call.
pub fn start(
    path: PathBuf,
    stop: Arc<AtomicBool>,
    send: impl Fn(f32, Option<Result<Sums, String>>) + Send + 'static,
) {
    std::thread::spawn(move || {
        let done = count(&path, &stop, |part| send(part, None)).map(|all| Sums {
            all,
            expected: beside(&path),
        });
        if !stop.load(Ordering::Relaxed) {
            send(1.0, Some(done.map_err(|e| e.to_string())));
        }
    });
}

fn count(path: &Path, stop: &AtomicBool, tell: impl Fn(f32)) -> io::Result<[String; 4]> {
    let mut file = std::fs::File::open(path)?;
    let total = file.metadata()?.len().max(1);
    let (mut md5, mut sha1) = (md5::Md5::new(), sha1::Sha1::new());
    let (mut sha256, mut sha512) = (sha2::Sha256::new(), sha2::Sha512::new());
    let mut buf = vec![0u8; 256 * 1024];
    let (mut read, mut last) = (0u64, Instant::now());
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        md5.update(&buf[..n]);
        sha1.update(&buf[..n]);
        sha256.update(&buf[..n]);
        sha512.update(&buf[..n]);
        read += n as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            tell((read as f64 / total as f64).min(1.0) as f32);
        }
    }
    Ok([
        hex(&md5.finalize()),
        hex(&sha1.finalize()),
        hex(&sha256.finalize()),
        hex(&sha512.finalize()),
    ])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The sum in `text` (a pasted sum, "sha256:…", a line of SHA256SUMS): its kind in
/// [`KINDS`] and itself in lower case.
pub fn parse(text: &str) -> Option<(usize, String)> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ':' | '=' | '*'))
        .find_map(|word| {
            let kind = KINDS.iter().position(|k| k.1 == word.len())?;
            word.chars()
                .all(|c| c.is_ascii_hexdigit())
                .then(|| (kind, word.to_lowercase()))
        })
}

/// The sum of `path` written in a file beside it: `name.sha256` and the like, or a line
/// of `SHA256SUMS` with its name. The strongest kind there is.
fn beside(path: &Path) -> Option<String> {
    let dir = path.parent()?;
    let name = path.file_name()?.to_str()?;
    let read = |file: PathBuf| -> Option<String> {
        let meta = file.metadata().ok()?;
        (meta.is_file() && meta.len() <= MAX_LIST)
            .then(|| std::fs::read(file).ok())
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    KINDS.iter().enumerate().rev().find_map(|(kind, (label, _))| {
        let id = label.replace('-', "");
        let own = read(dir.join(format!("{name}.{}", id.to_lowercase())))
            .and_then(|t| of_list(&t, name).or_else(|| parse(t.lines().next()?)));
        own.or_else(|| of_list(&read(dir.join(format!("{id}SUMS")))?, name))
            .filter(|(k, _)| *k == kind)
            .map(|(_, sum)| sum)
    })
}

/// The sum of the file `name` in a list (`SUM  name`, `SUM *name`, `KIND (name) = SUM`).
fn of_list(text: &str, name: &str) -> Option<(usize, String)> {
    let bsd = format!("({name}) = ");
    text.lines()
        .find(|line| {
            line.contains(&bsd)
                || line
                    .split_once(' ')
                    .map(|(_, rest)| rest.strip_prefix([' ', '*']).unwrap_or(rest))
                    .is_some_and(|n| n.strip_prefix("./").unwrap_or(n) == name)
        })
        .and_then(|line| match line.split_once(&bsd) {
            Some((_, sum)) => parse(sum),
            None => parse(line.split_once(' ')?.0),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn known_sums() {
        let dir = std::env::temp_dir().join(format!("amber-sums-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("test");
        let file = dir.join("abc.iso");
        std::fs::write(&file, "abc").expect("test");
        let all = count(&file, &AtomicBool::new(false), |_| {}).expect("test");
        assert_eq!(all[0], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(all[1], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            all[2],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(all[3].starts_with("ddaf35a193617abacc417349ae204131"));
        assert!(count(&file, &AtomicBool::new(true), |_| {}).is_err());

        assert_eq!(beside(&file), None);
        std::fs::write(
            dir.join("SHA256SUMS"),
            format!("{}  other.iso\n{EMPTY} *abc.iso\n", all[2]),
        )
        .expect("test");
        assert_eq!(beside(&file).as_deref(), Some(EMPTY));
        std::fs::write(dir.join("abc.iso.sha512"), format!("{}\n", all[3])).expect("test");
        assert_eq!(beside(&file), Some(all[3].clone()));
        std::fs::remove_dir_all(&dir).expect("test");
    }

    #[test]
    fn sums_in_texts() {
        let kind = |t: &str| parse(t).map(|p| p.0);
        assert_eq!(kind(EMPTY), Some(2));
        assert_eq!(kind(&format!("  sha256:{} ", EMPTY.to_uppercase())), Some(2));
        assert_eq!(parse(&EMPTY.to_uppercase()).expect("test").1, EMPTY);
        assert_eq!(kind(&format!("SHA256 (a b.iso) = {EMPTY}")), Some(2));
        assert_eq!(kind("900150983cd24fb0d6963f7d28e17f72  x"), Some(0));
        assert_eq!(kind("not a sum"), None);
        assert_eq!(kind(&EMPTY[1..]), None);
        let list = format!("SHA256 (a b.iso) = {EMPTY}\n");
        assert_eq!(of_list(&list, "a b.iso").expect("test").1, EMPTY);
        assert_eq!(of_list(&list, "b.iso"), None);
    }
}
