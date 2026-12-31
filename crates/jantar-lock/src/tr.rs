//! The locker's texts, one per language in the order of [`Lang`]: `[pl, en, de, es, lt, lv, et, nb, fr]`.

pub use jantar_config::Lang;

#[derive(Debug, Clone, Copy)]
pub enum Msg {
    Password,
    Checking,
    Wrong,
    UserName,
    OtherUser,
    Session,
    Restart,
    PowerOff,
    LoginBroken,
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
        UserName => [
            "Wpisz nazwę użytkownika",
            "Enter your user name",
            "Benutzernamen eingeben",
            "Introduzca su nombre de usuario",
            "Įveskite naudotojo vardą",
            "Ievadiet lietotājvārdu",
            "Sisestage kasutajanimi",
            "Skriv inn brukernavnet",
            "Saisissez votre nom d’utilisateur",
        ],
        OtherUser => [
            "Inny użytkownik",
            "Another user",
            "Anderer Benutzer",
            "Otro usuario",
            "Kitas naudotojas",
            "Cits lietotājs",
            "Teine kasutaja",
            "En annen bruker",
            "Autre utilisateur",
        ],
        Session => [
            "Sesja", "Session", "Sitzung", "Sesión", "Seansas", "Sesija", "Seanss", "Økt", "Session",
        ],
        Restart => [
            "Uruchom ponownie",
            "Restart",
            "Neu starten",
            "Reiniciar",
            "Paleisti iš naujo",
            "Pārstartēt",
            "Taaskäivita",
            "Start på nytt",
            "Redémarrer",
        ],
        PowerOff => [
            "Wyłącz",
            "Power off",
            "Ausschalten",
            "Apagar",
            "Išjungti",
            "Izslēgt",
            "Lülita välja",
            "Slå av",
            "Éteindre",
        ],
        LoginBroken => [
            "Nie udało się zalogować, spróbuj jeszcze raz",
            "Could not log in, try again",
            "Anmeldung fehlgeschlagen, bitte erneut versuchen",
            "No se pudo iniciar sesión, inténtelo de nuevo",
            "Nepavyko prisijungti, bandykite dar kartą",
            "Neizdevās pieteikties, mēģiniet vēlreiz",
            "Sisselogimine ebaõnnestus, proovige uuesti",
            "Kunne ikke logge inn, prøv igjen",
            "Échec de la connexion, réessayez",
        ],
    })
}
