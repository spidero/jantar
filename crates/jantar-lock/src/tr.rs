//! The locker's texts in Polish and English.

pub use jantar_config::Lang;

#[derive(Debug, Clone, Copy)]
pub enum Msg {
    Password,
    Checking,
    Wrong,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    match (lang, msg) {
        (Lang::Pl, Msg::Password) => "Wpisz hasło",
        (Lang::En, Msg::Password) => "Enter your password",
        (Lang::Pl, Msg::Checking) => "Sprawdzanie…",
        (Lang::En, Msg::Checking) => "Checking…",
        (Lang::Pl, Msg::Wrong) => "Złe hasło, spróbuj jeszcze raz",
        (Lang::En, Msg::Wrong) => "Wrong password, try again",
    }
}
