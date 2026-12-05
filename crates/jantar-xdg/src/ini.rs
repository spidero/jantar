//! The "desktop entry" key file format (`index.theme`, `.desktop`): `[Group]` headers,
//! `key=value` lines, `#` comments.

/// Groups in file order, each with its keys in file order.
pub struct KeyFile {
    groups: Vec<(String, Vec<(String, String)>)>,
}

impl KeyFile {
    pub fn parse(text: &str) -> Self {
        let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                groups.push((name.to_string(), Vec::new()));
            } else if let (Some((key, value)), Some((_, keys))) = (line.split_once('='), groups.last_mut()) {
                keys.push((key.trim().to_string(), value.trim().to_string()));
            }
        }
        Self { groups }
    }

    pub fn group(&self, name: &str) -> Option<Group<'_>> {
        self.groups
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, keys)| Group { keys })
    }
}

#[derive(Clone, Copy)]
pub struct Group<'a> {
    keys: &'a [(String, String)],
}

impl<'a> Group<'a> {
    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.keys.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// A localized key: `Name[pl_PL]`, `Name[pl]`, then `Name` (for `lang` like
    /// `pl_PL.UTF-8@euro`).
    pub fn localized(&self, key: &str, lang: &str) -> Option<&'a str> {
        let lang = lang.split(['.', '@']).next().unwrap_or_default();
        let short = lang.split('_').next().unwrap_or_default();
        [lang, short]
            .iter()
            .filter(|l| !l.is_empty())
            .find_map(|l| self.get(&format!("{key}[{l}]")))
            .or_else(|| self.get(key))
    }

    pub fn bool(&self, key: &str) -> bool {
        self.get(key) == Some("true")
    }
}

/// Unescape a string value (`\s`, `\n`, `\t`, `\r`, `\\`).
pub fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_keys_and_locales() {
        let f = KeyFile::parse(
            "# c\n[Desktop Entry]\nName=Files\nName[pl]=Pliki\nName[pl_PL]=Pliki PL\n[Other]\nX=1\n",
        );
        let g = f.group("Desktop Entry").expect("group");
        assert_eq!(g.localized("Name", "pl_PL.UTF-8"), Some("Pliki PL"));
        assert_eq!(g.localized("Name", "pl_AT"), Some("Pliki"));
        assert_eq!(g.localized("Name", "de_DE"), Some("Files"));
        assert_eq!(f.group("Other").and_then(|g| g.get("X")), Some("1"));
        assert_eq!(unescape(r"a\sb\\c"), r"a b\c");
    }
}
