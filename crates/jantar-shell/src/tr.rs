//! User-visible texts of the shell in Polish and English (a plain table: only a handful).

pub use jantar_config::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    WallpaperSettings,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    match (lang, msg) {
        (Lang::Pl, Msg::WallpaperSettings) => "Ustawienia tapety…",
        (Lang::En, Msg::WallpaperSettings) => "Wallpaper settings…",
    }
}
