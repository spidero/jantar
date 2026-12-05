//! The user interface language (Polish or English), shared by the shell and jantar-settings.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Pl,
    En,
}

impl Lang {
    /// The language for messages: the first set of LC_ALL, LC_MESSAGES, LANG (as gettext).
    pub fn detect() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        let locale = var("LC_ALL")
            .or_else(|| var("LC_MESSAGES"))
            .or_else(|| var("LANG"));
        Self::from_locale(locale.as_deref().unwrap_or(""))
    }

    /// "pl", "pl_PL.UTF-8", "pl_PL@euro" -> Polish; anything else -> English.
    pub fn from_locale(locale: &str) -> Self {
        let lang = locale.split(['_', '.', '@']).next().unwrap_or("");
        if lang.eq_ignore_ascii_case("pl") {
            Lang::Pl
        } else {
            Lang::En
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lang;

    #[test]
    fn locale_names() {
        assert_eq!(Lang::from_locale("pl_PL.UTF-8"), Lang::Pl);
        assert_eq!(Lang::from_locale("pl"), Lang::Pl);
        assert_eq!(Lang::from_locale("PL_pl@euro"), Lang::Pl);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("C"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
        assert_eq!(Lang::from_locale("plt_XX"), Lang::En);
    }
}
