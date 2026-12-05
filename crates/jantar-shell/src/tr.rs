//! User-visible texts in Polish and English, picked from the locale environment.
//! A plain table: the shell has only a handful of strings.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Pl,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    WallpaperSettings,
}

/// The language for messages: the first set of LC_ALL, LC_MESSAGES, LANG (as gettext).
pub fn detect() -> Lang {
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL")
        .or_else(|| var("LC_MESSAGES"))
        .or_else(|| var("LANG"));
    from_locale(locale.as_deref().unwrap_or(""))
}

fn from_locale(locale: &str) -> Lang {
    // "pl", "pl_PL.UTF-8", "pl_PL@euro"
    let lang = locale.split(['_', '.', '@']).next().unwrap_or("");
    if lang.eq_ignore_ascii_case("pl") {
        Lang::Pl
    } else {
        Lang::En
    }
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    match (lang, msg) {
        (Lang::Pl, Msg::WallpaperSettings) => "Ustawienia tapety…",
        (Lang::En, Msg::WallpaperSettings) => "Wallpaper settings…",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_names() {
        assert_eq!(from_locale("pl_PL.UTF-8"), Lang::Pl);
        assert_eq!(from_locale("pl"), Lang::Pl);
        assert_eq!(from_locale("PL_pl@euro"), Lang::Pl);
        assert_eq!(from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(from_locale("C"), Lang::En);
        assert_eq!(from_locale(""), Lang::En);
        assert_eq!(from_locale("plt_XX"), Lang::En);
    }
}
