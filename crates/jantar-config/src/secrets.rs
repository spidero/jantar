//! Passwords and keys in a `jantar.toml` that leaves the computer (a copy of the desktop):
//! found by the name of their key (plugins name their own settings) and as `user:password@`
//! in addresses.

use toml_edit::{DocumentMut, InlineTable, Item, TableLike, Value};

/// Parts of a key's name, without `-` and `_`, that mean "do not show this to anyone".
const NAMES: [&str; 11] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "credential",
    "apikey",
    "privatekey",
    "accesskey",
    "haslo",
    "hasło",
];

/// Where a value is: the keys down to it; `#2` is the third entry of a list.
pub type KeyPath = Vec<String>;

/// `text` without its secrets, and where they were.
pub fn without_secrets(text: &str) -> Result<(String, Vec<KeyPath>), String> {
    let mut doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    clean_table(doc.as_table_mut(), &mut Vec::new(), &mut found);
    let text = doc.to_string();
    let quiet = clean_comments(&text);
    // Lines that only look like comments, inside a text of several lines, may be needed.
    let quiet = quiet.parse::<DocumentMut>().map_or(text, |_| quiet);
    Ok((quiet, found))
}

/// The text without comments that hold a secret (`# password = "old"`).
fn clean_comments(text: &str) -> String {
    text.split_inclusive('\n')
        .filter_map(|line| {
            let Some(comment) = line.trim_start().strip_prefix('#') else {
                return Some(line.to_owned());
            };
            let secret = comment.split_once('=').is_some_and(|(key, value)| {
                let empty = matches!(value.trim(), "" | "\"\"" | "''" | "true" | "false");
                is_secret(key) && !empty
            });
            (!secret).then(|| without_password(line).unwrap_or_else(|| line.to_owned()))
        })
        .collect()
}

/// `text` with the secrets missing at `paths` taken from `current`, the file it replaces:
/// a copy brought back on the same computer does not lose them.
pub fn keep_secrets(text: &str, current: &str, paths: &[KeyPath]) -> Result<String, String> {
    let mut doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let Ok(current) = current.parse::<DocumentMut>() else {
        return Ok(doc.to_string());
    };
    for path in paths {
        // Entries of a list may be others now.
        if !path.iter().any(|k| k.starts_with('#')) {
            keep(current.as_table(), doc.as_table_mut(), path);
        }
    }
    Ok(doc.to_string())
}

fn keep(from: &dyn TableLike, to: &mut dyn TableLike, path: &[String]) {
    let Some((key, below)) = path.split_first() else {
        return;
    };
    let Some(value) = from.get(key) else { return };
    if !below.is_empty() {
        if let (Some(from), Some(to)) = (
            value.as_table_like(),
            to.get_mut(key).and_then(Item::as_table_like_mut),
        ) {
            keep(from, to, below);
        }
        return;
    }
    let same_address = |old: &Item| {
        let clean = value.as_str().and_then(without_password);
        clean.is_some() && clean.as_deref() == old.as_str()
    };
    if to.get(key).is_none_or(same_address) {
        to.insert(key, value.clone());
    }
}

fn is_secret(key: &str) -> bool {
    let key: String = key.to_lowercase().replace(['-', '_'], "");
    NAMES.iter().any(|n| key.contains(n))
}

fn clean_table(table: &mut dyn TableLike, path: &mut KeyPath, found: &mut Vec<KeyPath>) {
    let mut drop = Vec::new();
    for (key, item) in table.iter_mut() {
        path.push(key.get().to_owned());
        if is_secret(key.get()) && holds_something(item) {
            found.push(path.clone());
            drop.push(key.get().to_owned());
        } else {
            clean_item(item, path, found);
        }
        path.pop();
    }
    for key in drop {
        table.remove(&key);
    }
}

/// A switch such as `show_password = true` and an empty field are not secrets.
fn holds_something(item: &Item) -> bool {
    match item {
        Item::Value(Value::String(s)) => !s.value().is_empty(),
        Item::Value(Value::Boolean(_)) | Item::None => false,
        Item::Value(Value::Array(a)) => !a.is_empty(),
        _ => true,
    }
}

fn clean_item(item: &mut Item, path: &mut KeyPath, found: &mut Vec<KeyPath>) {
    match item {
        Item::Value(v) => clean_value(v, path, found),
        Item::Table(t) => clean_table(t, path, found),
        Item::ArrayOfTables(list) => {
            for (i, t) in list.iter_mut().enumerate() {
                path.push(format!("#{i}"));
                clean_table(t, path, found);
                path.pop();
            }
        }
        Item::None => {}
    }
}

fn clean_value(value: &mut Value, path: &mut KeyPath, found: &mut Vec<KeyPath>) {
    match value {
        Value::String(s) => {
            if let Some(clean) = without_password(s.value()) {
                let decor = value.decor().clone();
                *value = clean.into();
                *value.decor_mut() = decor;
                found.push(path.clone());
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter_mut().enumerate() {
                path.push(format!("#{i}"));
                clean_value(v, path, found);
                path.pop();
            }
        }
        Value::InlineTable(t) => clean_table(t as &mut InlineTable, path, found),
        _ => {}
    }
}

/// The text with `://user:password@` turned into `://user@`; None when there is none.
fn without_password(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\''))
            .unwrap_or(after.len());
        let host = &after[..end];
        match host
            .rsplit_once('@')
            .and_then(|(who, h)| Some((who.split_once(':')?.0, h)))
        {
            Some((user, host)) => {
                changed = true;
                if !user.is_empty() {
                    out.push_str(user);
                    out.push('@');
                }
                out.push_str(host);
            }
            None => out.push_str(host),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"version = 1 # mine
[kiosk]
url = "https://ala:kot@example.org/a"
[plugins.mail]
password = "abc"
show_password = true
host = "x"
[plugins.other]
api_key = ""
servers = [{ name = "a", token = "t1" }, { name = "b" }]
[[keys.custom]]
command = "curl https://u:p@h.org/x ftp://me@h.org"
"#;

    #[test]
    fn secrets_leave_and_the_rest_stays() {
        let (text, found) = without_secrets(FILE).expect("valid");
        for gone in ["kot", "abc", "t1", "u:p"] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        for kept in [
            "# mine",
            "https://ala@example.org/a",
            "show_password = true",
            "api_key = \"\"",
            "name = \"b\"",
            "curl https://u@h.org/x ftp://me@h.org",
        ] {
            assert!(text.contains(kept), "{kept} not in {text}");
        }
        let names: Vec<String> = found.iter().map(|p| p.join(".")).collect();
        assert_eq!(
            names,
            [
                "kiosk.url",
                "plugins.mail.password",
                "plugins.other.servers.#0.token",
                "keys.custom.#0.command"
            ]
        );
    }

    #[test]
    fn other_spellings_and_comments() {
        let text = "a = 1\n# password = \"old\"\n  #token='t2'\n# token = \"\"\n# see https://u:p2@h.org\n\
                    [plugins.x]\nprivate-key = \"k1\"\naccessKey = \"k2\"\nkeyboard = \"us\"\n# the keys = mine\n";
        let (clean, found) = without_secrets(text).expect("valid");
        for gone in ["old", "t2", "p2", "k1", "k2"] {
            assert!(!clean.contains(gone), "{gone} in {clean}");
        }
        for kept in [
            "a = 1",
            "# token = \"\"",
            "https://u@h.org",
            "keyboard",
            "# the keys = mine",
        ] {
            assert!(clean.contains(kept), "{kept} not in {clean}");
        }
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn the_same_computer_keeps_its_secrets() {
        let (text, found) = without_secrets(FILE).expect("valid");
        let back = keep_secrets(&text, FILE, &found).expect("valid");
        assert!(back.contains("password = \"abc\""), "{back}");
        assert!(back.contains("ala:kot@example.org"), "{back}");
        // Another address now: the copy's one is taken as it is.
        let other = FILE.replace("example.org/a", "example.com");
        let back = keep_secrets(&text, &other, &found).expect("valid");
        assert!(back.contains("https://ala@example.org/a"), "{back}");
        // A computer without them.
        assert_eq!(keep_secrets(&text, "version = 1\n", &found).expect("valid"), text);
    }
}
