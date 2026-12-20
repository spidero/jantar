//! Changing permissions: what the user types (an octal mode like `644`, or clauses like
//! chmod's `u+x,go-w`, `a=rX`), what it does to a mode, and applying it to files.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const SETUID: u32 = 0o4000;
const SETGID: u32 = 0o2000;
const STICKY: u32 = 0o1000;

/// A typed change of permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The whole mode.
    Set(u32),
    /// chmod's symbolic clauses, applied in order.
    Clauses(Vec<Clause>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    /// Which of user (0o700), group (0o070) and others (0o007).
    who: u32,
    op: u8,
    /// r, w, x as 4, 2, 1; `big_x` is X (x for folders, or where someone may run it).
    rwx: u32,
    big_x: bool,
    special: u32,
}

impl Change {
    /// `None` when `s` is neither an octal mode nor chmod's clauses.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        if s.bytes().all(|b| b.is_ascii_digit()) {
            return (s.len() <= 4)
                .then(|| u32::from_str_radix(s, 8).ok())
                .flatten()
                .map(Change::Set);
        }
        s.split(',')
            .map(clause)
            .collect::<Option<Vec<_>>>()
            .map(Change::Clauses)
    }

    /// The permission bits after the change, for a folder when `dir`.
    pub fn apply(&self, mode: u32, dir: bool) -> u32 {
        let mut m = mode & 0o7777;
        match self {
            Change::Set(set) => *set,
            Change::Clauses(clauses) => {
                for c in clauses {
                    let runnable = dir || m & 0o111 != 0;
                    let mut bits = c.rwx;
                    if c.big_x && runnable {
                        bits |= 1;
                    }
                    let mut add = 0;
                    for (mask, shift) in [(0o700, 6), (0o070, 3), (0o007, 0)] {
                        if c.who & mask != 0 {
                            add |= bits << shift;
                        }
                    }
                    let mut special = 0;
                    if c.special & SETUID != 0 && c.who & 0o700 != 0 {
                        special |= SETUID;
                    }
                    if c.special & SETGID != 0 && c.who & 0o070 != 0 {
                        special |= SETGID;
                    }
                    if c.special & STICKY != 0 && c.who & 0o007 != 0 {
                        special |= STICKY;
                    }
                    add |= special;
                    match c.op {
                        b'+' => m |= add,
                        b'-' => m &= !add,
                        _ => {
                            let mut clear = c.who;
                            if c.who & 0o700 != 0 {
                                clear |= SETUID;
                            }
                            if c.who & 0o070 != 0 {
                                clear |= SETGID;
                            }
                            if c.who & 0o007 != 0 {
                                clear |= STICKY;
                            }
                            m = (m & !clear) | add;
                        }
                    }
                }
                m
            }
        }
    }
}

/// One clause: `[ugoa]*[+-=][rwxXst]*`; no letters before the sign means everyone.
fn clause(s: &str) -> Option<Clause> {
    let at = s.find(['+', '-', '='])?;
    let (who_s, rest) = s.split_at(at);
    let mut who = 0;
    for c in who_s.chars() {
        who |= match c {
            'u' => 0o700,
            'g' => 0o070,
            'o' => 0o007,
            'a' => 0o777,
            _ => return None,
        };
    }
    if who == 0 {
        who = 0o777;
    }
    let op = rest.as_bytes()[0];
    let mut c = Clause {
        who,
        op,
        rwx: 0,
        big_x: false,
        special: 0,
    };
    for p in rest[1..].chars() {
        match p {
            'r' => c.rwx |= 4,
            'w' => c.rwx |= 2,
            'x' => c.rwx |= 1,
            'X' => c.big_x = true,
            's' => c.special |= SETUID | SETGID,
            't' => c.special |= STICKY,
            _ => return None,
        }
    }
    Some(c)
}

/// `drwxr-xr-x`, with s/S and t/T for the special bits.
pub fn rwx(mode: u32) -> String {
    let mut s = String::from(match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        _ => '-',
    });
    for (shift, special, on, off) in [
        (6, SETUID, 's', 'S'),
        (3, SETGID, 's', 'S'),
        (0, STICKY, 't', 'T'),
    ] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(match (bits & 1 != 0, mode & special != 0) {
            (true, true) => on,
            (false, true) => off,
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    s
}

/// The mode as it is typed: three digits, four with special bits.
pub fn octal(mode: u32) -> String {
    let m = mode & 0o7777;
    if m > 0o777 {
        format!("{m:04o}")
    } else {
        format!("{m:03o}")
    }
}

/// Changes the permissions of `paths` (and, if `inside`, of everything in the folders
/// among them). Links are left alone. Returns the failures, "name: error".
pub fn change(paths: &[PathBuf], how: &Change, inside: bool) -> Vec<String> {
    let mut errors = Vec::new();
    for p in paths {
        one(p, how, inside, &mut errors);
    }
    errors
}

fn one(path: &Path, how: &Change, inside: bool, errors: &mut Vec<String>) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let dir = meta.is_dir();
    let old = meta.mode() & 0o7777;
    let new = how.apply(old, dir);
    // A folder made unreadable first could not be walked: walk it before.
    if dir && inside {
        match std::fs::read_dir(path) {
            Ok(rd) => {
                for e in rd.flatten() {
                    one(&e.path(), how, inside, errors);
                }
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if new != old
        && let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(new))
    {
        errors.push(format!("{}: {e}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str, mode: u32, dir: bool) -> u32 {
        Change::parse(s).expect("parses").apply(mode, dir)
    }

    #[test]
    fn octal_and_clauses() {
        assert_eq!(ch("755", 0o644, false), 0o755);
        assert_eq!(ch("0600", 0o644, false), 0o600);
        assert_eq!(Change::parse("8"), None);
        assert_eq!(Change::parse("77777"), None);
        assert_eq!(Change::parse(""), None);
        assert_eq!(Change::parse("u+q"), None);
        assert_eq!(Change::parse("rw"), None);
        assert_eq!(ch("u+x", 0o644, false), 0o744);
        assert_eq!(ch("+x", 0o644, false), 0o755);
        assert_eq!(ch("go-w", 0o666, false), 0o644);
        assert_eq!(ch("u=rw,go=r", 0o777, false), 0o644);
        assert_eq!(ch("a=rX", 0o600, false), 0o444);
        assert_eq!(ch("a=rX", 0o700, false), 0o555);
        assert_eq!(ch("a=rX", 0o600, true), 0o555);
        assert_eq!(ch("u+s,+t", 0o755, true), 0o5755);
        assert_eq!(ch("u=rwx", 0o4755, false), 0o755);
    }

    #[test]
    fn shown() {
        assert_eq!(rwx(0o100644), "-rw-r--r--");
        assert_eq!(rwx(0o040755), "drwxr-xr-x");
        assert_eq!(rwx(0o041777), "drwxrwxrwt");
        assert_eq!(rwx(0o104644), "-rwSr--r--");
        assert_eq!(octal(0o100644), "644");
        assert_eq!(octal(0o1777), "1777");
    }

    #[test]
    fn changing_a_tree() {
        let dir = std::env::temp_dir().join(format!("amber-perms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("in")).expect("dirs");
        std::fs::write(dir.join("in/a.sh"), "").expect("write");
        std::fs::write(dir.join("b.txt"), "").expect("write");
        let mode = |p: &str| std::fs::metadata(dir.join(p)).expect("stat").mode() & 0o7777;
        let set = |p: &str, m: u32| {
            std::fs::set_permissions(dir.join(p), std::fs::Permissions::from_mode(m)).expect("chmod")
        };
        set("in/a.sh", 0o600);
        set("b.txt", 0o600);
        let how = Change::parse("go+rX").expect("parses");
        assert!(change(&[dir.join("in")], &how, false).is_empty());
        assert_eq!(mode("in/a.sh"), 0o600);
        assert!(change(&[dir.join("in"), dir.join("b.txt")], &how, true).is_empty());
        assert_eq!(mode("in/a.sh"), 0o644);
        assert_eq!(mode("b.txt"), 0o644);
        assert_eq!(mode("in") & 0o055, 0o055);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
