//! `jantar-remote setup`: the login, the password and the key that wayvnc needs before the
//! plugin opens the screen to a network, in ~/.config/wayvnc/config. It adds what is
//! missing and leaves what is there; only `--replace` changes the login and password.
//!
//! `state` and `login` are the same for a program, the settings window: it neither parses the
//! file nor writes it.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};

/// The plugin takes no shorter password.
const SHORTEST: usize = 12;
/// The protocol sends the lengths of the login and the password as one byte.
const LONGEST: usize = 255;
const KEY: &str = "rsa_key.pem";

type Result<T> = std::result::Result<T, String>;

pub fn run(replace: bool) -> Result<()> {
    if rustix::process::getuid().is_root() {
        return Err("run it as the user whose screen it is, not as root".into());
    }
    let dir = directory()?;
    let stdin = io::stdin();
    let secret = stdin.is_terminal();
    setup(&dir, replace, &mut stdin.lock(), secret, &mut io::stdout())
}

/// What is set up, as `name=value` lines. Never the password itself.
pub fn state() -> Result<String> {
    state_in(&directory()?)
}

fn state_in(dir: &Path) -> Result<String> {
    let config = read(&dir.join("config"))?;
    let login = config.get("username").map_or_else(user, str::to_owned);
    let password = if config.has_login() { "set" } else { "missing" };
    let mut text = format!("login={login}\npassword={password}\n");
    if let Some(print) = config.key_file(dir).and_then(|k| print_of(&k).ok()) {
        text.push_str(&format!("fingerprint={print}\n"));
    }
    Ok(text)
}

/// Set the login and the password, a line each on the standard input (arguments could be read
/// by other users), and make the key if there is none. An empty password: one is made up and
/// printed, as `password=…`.
pub fn login() -> Result<String> {
    if rustix::process::getuid().is_root() {
        return Err("run it as the user whose screen it is, not as root".into());
    }
    login_in(&directory()?, &mut io::stdin().lock())
}

fn login_in(dir: &Path, input: &mut impl BufRead) -> Result<String> {
    let login = ask("", input, &mut io::sink())?;
    let password = ask("", input, &mut io::sink())?;
    fits("the login", &login, 1)?;
    let made_up = password.is_empty();
    let password = if made_up { random()? } else { password };
    fits("the password", &password, SHORTEST)?;
    let mut config = read(&dir.join("config"))?;
    config.set_login(&login, &password);
    make_directory(dir)?;
    // The key first: an error means that the old password still counts.
    if config.needs_key(dir) {
        add_key(dir, &mut config)?;
    } else if let Some(key) = config.key_file(dir) {
        private(&key)?;
    }
    store(&dir.join("config"), &config.text())?;
    Ok(if made_up {
        format!("password={password}\n")
    } else {
        String::new()
    })
}

/// The fingerprint of the key in use.
pub fn fingerprint() -> Result<String> {
    let dir = directory()?;
    let config = read(&dir.join("config"))?;
    match config.key_file(&dir) {
        Some(key) => print_of(&key),
        None => Err(format!(
            "no rsa_private_key_file in {}: run jantar-remote setup",
            dir.join("config").display()
        )),
    }
}

fn directory() -> Result<PathBuf> {
    let set = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    set("XDG_CONFIG_HOME")
        .or_else(|| set("HOME").map(|h| h.join(".config")))
        .map(|c| c.join("wayvnc"))
        .ok_or_else(|| "HOME is not set".into())
}

fn setup(
    dir: &Path,
    replace: bool,
    input: &mut impl BufRead,
    secret: bool,
    out: &mut impl Write,
) -> Result<()> {
    let file = dir.join("config");
    let mut config = read(&file)?;
    let say = |out: &mut dyn Write, s: &str| writeln!(out, "{s}").map_err(|e| e.to_string());
    let ask_login = replace || !config.has_login();
    let make_key = config.needs_key(dir);

    let mut made_up = None;
    if ask_login {
        say(
            out,
            "A login and a password for the remote desktop. They have nothing to do with",
        )?;
        say(
            out,
            "your account on this computer: do not use its password here.",
        )?;
        let suggested = config.get("username").map_or_else(user, str::to_owned);
        let login = ask(&format!("Login [{suggested}]: "), input, out)?;
        let login = if login.is_empty() { suggested } else { login };
        fits("the login", &login, 1)?;
        let password = {
            let _hidden = if secret { Some(Hidden::new()?) } else { None };
            let p = ask(
                &format!("Password, at least {SHORTEST} characters (empty: make one up): "),
                input,
                out,
            )?;
            if !p.is_empty() {
                fits("the password", &p, SHORTEST)?;
                if ask("\nThe same again: ", input, out)? != p {
                    return Err("the two passwords differ; nothing was changed".into());
                }
            }
            say(out, "")?;
            p
        };
        let password = if password.is_empty() {
            let p = random()?;
            made_up = Some(p.clone());
            p
        } else {
            password
        };
        config.set_login(&login, &password);
    }

    make_directory(dir)?;
    if make_key {
        add_key(dir, &mut config)?;
    }
    if ask_login || make_key {
        store(&file, &config.text())?;
        say(out, &format!("Written: {}", file.display()))?;
    } else {
        private(&file)?;
        say(out, &format!("Already set up: {}", file.display()))?;
        say(out, "(a new login and password: jantar-remote setup --replace)")?;
    }
    if let Some(p) = made_up {
        say(out, &format!("\nPassword: {p}"))?;
        say(
            out,
            "Keep it where you keep your passwords; it is not shown again.",
        )?;
    }
    if let Some(key) = config.key_file(dir) {
        private(&key)?;
        say(out, &format!("\nKey fingerprint: {}", print_of(&key)?))?;
        say(
            out,
            "Compare it with what the viewer shows when it first connects.",
        )?;
    }
    say(
        out,
        "\nNothing is open yet. In the settings, Plugins, Remote desktop: fill in the network",
    )?;
    say(
        out,
        "address, then click VNC on the panel twice. If it is on now, turn it off and on.",
    )
}

fn make_directory(dir: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

fn add_key(dir: &Path, config: &mut Config) -> Result<()> {
    let key = dir.join(KEY);
    // One left from before is as good as a new one.
    if !key.exists() {
        generate(&key)?;
    }
    private(&key)?;
    // A path of its own does not change what other paths in the file mean.
    let key = key.to_str().ok_or("the path is not UTF-8")?;
    config.set("rsa_private_key_file", key);
    Ok(())
}

fn user() -> String {
    std::env::var("USER").unwrap_or_default()
}

fn ask(question: &str, input: &mut impl BufRead, out: &mut impl Write) -> Result<String> {
    write!(out, "{question}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) => Err("no answer; nothing was changed".into()),
        Ok(_) => Ok(line.trim_end_matches(['\n', '\r']).to_owned()),
        Err(e) => Err(e.to_string()),
    }
}

/// What the file and the protocol can carry (wayvnc trims the spaces around a value).
fn fits(what: &str, value: &str, shortest: usize) -> Result<()> {
    if value.chars().count() < shortest {
        Err(format!(
            "{what} needs at least {shortest} characters; nothing was changed"
        ))
    } else if value.len() > LONGEST {
        Err(format!("{what} is too long; nothing was changed"))
    } else if value.trim() != value || value.chars().any(char::is_control) {
        Err(format!(
            "{what} cannot begin or end with a space or have control characters; nothing was changed"
        ))
    } else {
        Ok(())
    }
}

/// The terminal does not show what is typed, until dropped.
struct Hidden(rustix::termios::Termios);

impl Hidden {
    fn new() -> Result<Self> {
        let before = tcgetattr(io::stdin()).map_err(|e| e.to_string())?;
        let mut quiet = before.clone();
        quiet.local_modes.remove(LocalModes::ECHO);
        tcsetattr(io::stdin(), OptionalActions::Flush, &quiet).map_err(|e| e.to_string())?;
        Ok(Self(before))
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

/// Twenty characters that cannot be mistaken for each other, in groups (99 bits).
fn random() -> Result<String> {
    const FROM: &[u8; 31] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut text = String::new();
    let mut n = 0;
    while n < 20 {
        let mut byte = [0u8; 1];
        rustix::rand::getrandom(&mut byte, rustix::rand::GetRandomFlags::empty())
            .map_err(|e| e.to_string())?;
        // 248 = 8 * 31: each character is as likely as another.
        if byte[0] < 248 {
            if n > 0 && n % 5 == 0 {
                text.push('-');
            }
            text.push(char::from(FROM[usize::from(byte[0]) % FROM.len()]));
            n += 1;
        }
    }
    Ok(text)
}

fn generate(key: &Path) -> Result<()> {
    let made = Command::new("ssh-keygen")
        .args([
            "-q", "-m", "pem", "-t", "rsa", "-b", "3072", "-N", "", "-C", "", "-f",
        ])
        .arg(key)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("ssh-keygen (package openssh-client or openssh): {e}"))?;
    made.success()
        .then_some(())
        .ok_or_else(|| "ssh-keygen made no key".into())
}

/// Nobody else can read it (the plugin insists).
fn private(file: &Path) -> Result<()> {
    let e = |e: io::Error| format!("{}: {e}", file.display());
    let mode = fs::metadata(file).map_err(e)?.permissions().mode();
    if mode & 0o077 != 0 {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).map_err(e)?;
    }
    Ok(())
}

/// Written aside, for this user only from the start, and renamed.
fn store(file: &Path, text: &str) -> Result<()> {
    let new = file.with_extension("new");
    let _ = fs::remove_file(&new);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)
        .and_then(|mut f: File| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&new, file))
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// As TigerVNC shows it: the first 8 bytes of the SHA-1 of the key's length in bits, its
/// modulus and its exponent (padded to the modulus).
fn print_of(key: &Path) -> Result<String> {
    let out = Command::new("ssh-keygen")
        .arg("-y")
        .arg("-f")
        .arg(key)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("ssh-keygen (package openssh-client or openssh): {e}"))?;
    let hashed = public(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("{}: not an RSA key without a passphrase", key.display()))?;
    let mut sum = Command::new("sha1sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sha1sum: {e}"))?;
    if let Some(mut i) = sum.stdin.take() {
        i.write_all(&hashed).map_err(|e| format!("sha1sum: {e}"))?;
    }
    let sum = sum.wait_with_output().map_err(|e| format!("sha1sum: {e}"))?;
    let sum = String::from_utf8_lossy(&sum.stdout);
    let first = sum.get(..16).ok_or("sha1sum gave no sum")?;
    let pairs: Vec<&str> = (0..8).filter_map(|i| first.get(2 * i..2 * i + 2)).collect();
    Ok(pairs.join("-"))
}

/// What is hashed, from "ssh-rsa BASE64" (fields with their lengths: name, exponent, modulus).
fn public(line: &str) -> Option<Vec<u8>> {
    let blob = STANDARD
        .decode(line.strip_prefix("ssh-rsa ")?.split_whitespace().next()?)
        .ok()?;
    let mut rest = &blob[..];
    let mut field = || {
        let (len, after) = rest.split_first_chunk::<4>()?;
        let (f, after) = after.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        rest = after;
        // (A zero in front only says that the number is not negative.)
        Some(f.strip_prefix(&[0]).unwrap_or(f))
    };
    let (_, e, n) = (field()?, field()?, field()?);
    let bits = u32::try_from(n.len() * 8).ok()?;
    let mut all = bits.to_be_bytes().to_vec();
    all.extend_from_slice(n);
    all.resize(4 + n.len() + n.len().checked_sub(e.len())?, 0);
    all.extend_from_slice(e);
    Some(all)
}

/// wayvnc's configuration: `key=value` lines, the last one of a key counts.
#[derive(Default)]
struct Config(Vec<String>);

fn read(file: &Path) -> Result<Config> {
    match fs::read_to_string(file) {
        Ok(t) => Ok(Config(t.lines().map(str::to_owned).collect())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

impl Config {
    fn pair(line: &str) -> Option<(&str, &str)> {
        let line = line.trim();
        if line.starts_with('#') {
            return None;
        }
        line.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .filter_map(|l| Self::pair(l))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
            .filter(|v| !v.is_empty())
    }

    fn yes(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v != "false")
    }

    fn remove(&mut self, key: &str) {
        self.0.retain(|l| Self::pair(l).is_none_or(|(k, _)| k != key));
    }

    fn set(&mut self, key: &str, value: &str) {
        self.remove(key);
        self.0.push(format!("{key}={value}"));
    }

    fn set_login(&mut self, login: &str, password: &str) {
        self.remove("enable_pam");
        self.set("username", login);
        self.set("password", password);
    }

    fn has_login(&self) -> bool {
        self.yes("enable_pam")
            || (self.get("username").is_some() && self.get("password").is_some_and(|p| p.len() >= SHORTEST))
    }

    fn has_key(&self) -> bool {
        self.get("rsa_private_key_file").is_some()
            || (self.get("private_key_file").is_some() && self.get("certificate_file").is_some())
    }

    /// There is no key, or its file is gone.
    fn needs_key(&self, dir: &Path) -> bool {
        !self.has_key() || self.key_file(dir).is_some_and(|k| !k.exists())
    }

    fn key_file(&self, dir: &Path) -> Option<PathBuf> {
        let key = self.get("rsa_private_key_file")?;
        // (`join` keeps an absolute path as it is.)
        Some(if self.yes("use_relative_paths") {
            dir.join(key)
        } else {
            key.into()
        })
    }

    fn text(&self) -> String {
        self.0.iter().map(|l| format!("{l}\n")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("jantar-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d.join("wayvnc")
    }

    fn go(dir: &Path, replace: bool, typed: &str) -> Result<String> {
        let mut out = Vec::new();
        setup(dir, replace, &mut typed.as_bytes(), false, &mut out)?;
        Ok(String::from_utf8(out).expect("text"))
    }

    fn mode(file: &Path) -> u32 {
        fs::metadata(file).expect("file").permissions().mode() & 0o777
    }

    #[test]
    fn a_clean_computer_then_again_then_a_new_password() {
        let d = dir("clean");
        let said = go(&d, false, "anna\n\n").expect("set up");
        let config = read(&d.join("config")).expect("config");
        assert_eq!(config.get("username"), Some("anna"));
        let made = config.get("password").expect("password").to_owned();
        assert_eq!(made.len(), 23);
        assert!(said.contains(&format!("Password: {made}\n")));
        assert!(config.has_login() && config.has_key());
        let key = config.key_file(&d).expect("key");
        assert_eq!(
            (mode(&d), mode(&d.join("config")), mode(&key)),
            (0o700, 0o600, 0o600)
        );
        let print = print_of(&key).expect("fingerprint");
        assert_eq!((print.len(), said.contains(&print)), (23, true));

        // Again: nothing asked, nothing changed, the password not shown.
        let before = fs::read(d.join("config")).expect("config");
        let said = go(&d, false, "").expect("already");
        assert!(said.contains("Already set up") && said.contains(&print) && !said.contains(&made));
        assert_eq!(fs::read(d.join("config")).expect("config"), before);

        // Another password: the login offered is the old one, the key stays.
        go(&d, true, "\ncorrect horse battery\ncorrect horse battery\n").expect("replaced");
        let config = read(&d.join("config")).expect("config");
        assert_eq!(config.get("username"), Some("anna"));
        assert_eq!(config.get("password"), Some("correct horse battery"));
        assert_eq!(
            print_of(&config.key_file(&d).expect("key")).expect("fingerprint"),
            print
        );
        let _ = fs::remove_dir_all(d.parent().expect("parent"));
    }

    #[test]
    fn what_is_refused_changes_nothing() {
        let d = dir("refused");
        for typed in [
            "anna\nshort\nshort\n",
            "anna\ncorrect horse battery\ncorrect horse batterz\n",
            "anna\n a password with a space\n a password with a space\n",
            "anna\n",
            "",
        ] {
            assert!(go(&d, false, typed).is_err(), "{typed:?}");
            assert!(!d.exists(), "{typed:?}");
        }
    }

    #[test]
    fn only_what_is_missing_is_added() {
        let d = dir("missing");
        fs::create_dir_all(&d).expect("mkdir");
        let text =
            "# mine\nuse_relative_paths=true\nxkb_layout=pl\nusername=jan\npassword = a long password\n";
        fs::write(d.join("config"), text).expect("write");
        go(&d, false, "").expect("key added");
        let now = fs::read_to_string(d.join("config")).expect("config");
        assert_eq!(
            now,
            format!("{text}rsa_private_key_file={}\n", d.join(KEY).display())
        );
        assert_eq!(mode(&d.join("config")), 0o600);
        let _ = fs::remove_dir_all(d.parent().expect("parent"));
    }

    #[test]
    fn for_the_settings_window() {
        let d = dir("window");
        let state = |d: &Path| state_in(d).expect("state");
        assert!(state(&d).contains("password=missing\n") && !state(&d).contains("fingerprint="));
        for typed in [
            "anna\nshort\n",
            "\na long password\n",
            "anna\n a long password\n",
            "anna\n",
        ] {
            assert!(login_in(&d, &mut typed.as_bytes()).is_err(), "{typed:?}");
            assert!(!d.exists(), "{typed:?}");
        }
        assert_eq!(
            login_in(&d, &mut "anna\na long password\n".as_bytes()),
            Ok(String::new())
        );
        let now = state(&d);
        assert!(now.starts_with("login=anna\npassword=set\nfingerprint=") && !now.contains("a long"));
        assert_eq!(mode(&d.join("config")), 0o600);
        // Made up: told once; the key stays, and so does the rest of the file.
        let key = fs::read(d.join(KEY)).expect("key");
        let text = fs::read_to_string(d.join("config")).expect("config");
        fs::write(
            d.join("config"),
            format!("xkb_layout=pl\nenable_pam=true\n{text}"),
        )
        .expect("write");
        let said = login_in(&d, &mut "jan\n\n".as_bytes()).expect("made up");
        let config = read(&d.join("config")).expect("config");
        assert_eq!(
            said,
            format!("password={}\n", config.get("password").expect("password"))
        );
        assert_eq!(
            (config.get("username"), config.get("xkb_layout")),
            (Some("jan"), Some("pl"))
        );
        assert!(!config.yes("enable_pam"));
        assert_eq!(fs::read(d.join(KEY)).expect("key"), key);
        // The key's file is gone: another one, not an error after the password changed.
        let gone = config.text().replace(KEY, "gone.pem");
        assert!(gone.contains("gone.pem"));
        fs::write(d.join("config"), gone).expect("write");
        assert!(login_in(&d, &mut "jan\n\n".as_bytes()).is_ok_and(|s| s.starts_with("password=")));
        assert!(state(&d).contains("fingerprint="));
        let _ = fs::remove_dir_all(d.parent().expect("parent"));
    }

    #[test]
    fn hashed_as_tigervnc_does() {
        // Name "ssh-rsa", exponent 65537, modulus 0x80…01 (8 bytes).
        let mut blob = Vec::new();
        for f in [&b"ssh-rsa"[..], &[1, 0, 1], &[0, 0x80, 0, 0, 0, 0, 0, 0, 1]] {
            blob.extend_from_slice(&(f.len() as u32).to_be_bytes());
            blob.extend_from_slice(f);
        }
        let line = format!("ssh-rsa {} me\n", STANDARD.encode(blob));
        assert_eq!(
            public(&line).expect("key"),
            [0, 0, 0, 64, 0x80, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 1]
        );
        assert_eq!(public("ssh-ed25519 AAAA"), None);
    }
}
