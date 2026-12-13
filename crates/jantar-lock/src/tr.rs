//! The locker's texts, one per language in the order of [`Lang`]: `[pl, en, de, es, lt, lv, et, nb, fr]`.

pub use jantar_config::Lang;

#[derive(Debug, Clone, Copy)]
pub enum Msg {
    Password,
    Checking,
    Wrong,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    use Msg::*;
    lang.pick(match msg {
        Password => [
            "Wpisz hasło",
            "Enter your password",
            "Passwort eingeben",
            "Introduzca su contraseña",
            "Įveskite slaptažodį",
            "Ievadiet paroli",
            "Sisestage parool",
            "Skriv inn passordet",
            "Saisissez votre mot de passe",
        ],
        Checking => [
            "Sprawdzanie…",
            "Checking…",
            "Wird geprüft…",
            "Comprobando…",
            "Tikrinama…",
            "Pārbauda…",
            "Kontrollimine…",
            "Kontrollerer…",
            "Vérification…",
        ],
        Wrong => [
            "Złe hasło, spróbuj jeszcze raz",
            "Wrong password, try again",
            "Falsches Passwort, bitte erneut versuchen",
            "Contraseña incorrecta, inténtelo de nuevo",
            "Neteisingas slaptažodis, bandykite dar kartą",
            "Nepareiza parole, mēģiniet vēlreiz",
            "Vale parool, proovige uuesti",
            "Feil passord, prøv igjen",
            "Mot de passe incorrect, réessayez",
        ],
    })
}
