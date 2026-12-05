//! User-visible texts of the shell in Polish and English (a plain table: only a handful).

pub use jantar_config::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    WallpaperSettings,
    Computer,
    Trash,
    Open,
    EmptyTrash,
    EmptyTrashConfirm,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    match (lang, msg) {
        (Lang::Pl, Msg::WallpaperSettings) => "Ustawienia tapety…",
        (Lang::En, Msg::WallpaperSettings) => "Wallpaper settings…",
        (Lang::Pl, Msg::Computer) => "Komputer",
        (Lang::En, Msg::Computer) => "Computer",
        (Lang::Pl, Msg::Trash) => "Kosz",
        (Lang::En, Msg::Trash) => "Trash",
        (Lang::Pl, Msg::Open) => "Otwórz",
        (Lang::En, Msg::Open) => "Open",
        (Lang::Pl, Msg::EmptyTrash) => "Opróżnij kosz…",
        (Lang::En, Msg::EmptyTrash) => "Empty trash…",
        (Lang::Pl, Msg::EmptyTrashConfirm) => "Usuń trwale zawartość kosza",
        (Lang::En, Msg::EmptyTrashConfirm) => "Delete the trash contents for good",
    }
}
