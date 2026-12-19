//! amber's texts in the languages of the shell: `[pl, en, de, es, lt, lv, et, nb, fr]`.

use jantar_config::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Name,
    Size,
    Modified,
    Copy,
    Move,
    NewFolder,
    ToTrash,
    Quit,
    Hidden,
    Panels,
    CopyTo,
    MoveTo,
    TrashAsk,
    NewFolderAsk,
    Copying,
    Moving,
    Trashing,
    Failed,
    Folders,
    Files,
    Marked,
    Free,
    Trash,
    Keys,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    lang.pick(match msg {
        Msg::Name => [
            "Nazwa",
            "Name",
            "Name",
            "Nombre",
            "Pavadinimas",
            "Nosaukums",
            "Nimi",
            "Navn",
            "Nom",
        ],
        Msg::Size => [
            "Rozmiar",
            "Size",
            "Größe",
            "Tamaño",
            "Dydis",
            "Izmērs",
            "Suurus",
            "Størrelse",
            "Taille",
        ],
        Msg::Modified => [
            "Zmieniony",
            "Modified",
            "Geändert",
            "Modificado",
            "Pakeista",
            "Mainīts",
            "Muudetud",
            "Endret",
            "Modifié",
        ],
        Msg::Copy => [
            "Kopiuj",
            "Copy",
            "Kopieren",
            "Copiar",
            "Kopijuoti",
            "Kopēt",
            "Kopeeri",
            "Kopier",
            "Copier",
        ],
        Msg::Move => [
            "Przenieś",
            "Move",
            "Verschieben",
            "Mover",
            "Perkelti",
            "Pārvietot",
            "Teisalda",
            "Flytt",
            "Déplacer",
        ],
        Msg::NewFolder => [
            "Nowy katalog",
            "New folder",
            "Neuer Ordner",
            "Nueva carpeta",
            "Naujas aplankas",
            "Jauna mape",
            "Uus kaust",
            "Ny mappe",
            "Nouveau dossier",
        ],
        Msg::ToTrash => [
            "Do Kosza",
            "To Trash",
            "Papierkorb",
            "A la papelera",
            "Į šiukšlinę",
            "Uz miskasti",
            "Prügikasti",
            "Papirkurv",
            "Corbeille",
        ],
        Msg::Quit => [
            "Zamknij",
            "Quit",
            "Beenden",
            "Salir",
            "Uždaryti",
            "Aizvērt",
            "Sulge",
            "Avslutt",
            "Quitter",
        ],
        Msg::Hidden => [
            "Ukryte",
            "Hidden",
            "Versteckte",
            "Ocultos",
            "Paslėpti",
            "Slēptie",
            "Peidetud",
            "Skjulte",
            "Cachés",
        ],
        Msg::Panels => [
            "1/2 panele",
            "1/2 panels",
            "1/2 Bereiche",
            "1/2 paneles",
            "1/2 skydeliai",
            "1/2 paneļi",
            "1/2 paneeli",
            "1/2 paneler",
            "1/2 panneaux",
        ],
        Msg::CopyTo => [
            "Kopiuj ({n}) do:",
            "Copy ({n}) to:",
            "Kopieren ({n}) nach:",
            "Copiar ({n}) a:",
            "Kopijuoti ({n}) į:",
            "Kopēt ({n}) uz:",
            "Kopeeri ({n}) asukohta:",
            "Kopier ({n}) til:",
            "Copier ({n}) vers :",
        ],
        Msg::MoveTo => [
            "Przenieś ({n}) do:",
            "Move ({n}) to:",
            "Verschieben ({n}) nach:",
            "Mover ({n}) a:",
            "Perkelti ({n}) į:",
            "Pārvietot ({n}) uz:",
            "Teisalda ({n}) asukohta:",
            "Flytt ({n}) til:",
            "Déplacer ({n}) vers :",
        ],
        Msg::TrashAsk => [
            "Przenieść do Kosza ({n})?",
            "Move to the Trash ({n})?",
            "In den Papierkorb verschieben ({n})?",
            "¿Mover a la papelera ({n})?",
            "Perkelti į šiukšlinę ({n})?",
            "Pārvietot uz miskasti ({n})?",
            "Teisaldada prügikasti ({n})?",
            "Flytte til papirkurven ({n})?",
            "Mettre à la corbeille ({n}) ?",
        ],
        Msg::NewFolderAsk => [
            "Nazwa nowego katalogu:",
            "Name of the new folder:",
            "Name des neuen Ordners:",
            "Nombre de la nueva carpeta:",
            "Naujo aplanko pavadinimas:",
            "Jaunās mapes nosaukums:",
            "Uue kausta nimi:",
            "Navn på den nye mappen:",
            "Nom du nouveau dossier :",
        ],
        Msg::Copying => [
            "Kopiowanie",
            "Copying",
            "Kopieren",
            "Copiando",
            "Kopijuojama",
            "Kopē",
            "Kopeerimine",
            "Kopierer",
            "Copie",
        ],
        Msg::Moving => [
            "Przenoszenie",
            "Moving",
            "Verschieben",
            "Moviendo",
            "Perkeliama",
            "Pārvieto",
            "Teisaldamine",
            "Flytter",
            "Déplacement",
        ],
        Msg::Trashing => [
            "Do Kosza",
            "To the Trash",
            "In den Papierkorb",
            "A la papelera",
            "Į šiukšlinę",
            "Uz miskasti",
            "Prügikasti",
            "Til papirkurven",
            "Vers la corbeille",
        ],
        Msg::Failed => [
            "Nie udało się:",
            "Failed:",
            "Fehlgeschlagen:",
            "Falló:",
            "Nepavyko:",
            "Neizdevās:",
            "Ebaõnnestus:",
            "Mislyktes:",
            "Échec :",
        ],
        Msg::Folders => [
            "Katalogi", "Folders", "Ordner", "Carpetas", "Aplankai", "Mapes", "Kaustad", "Mapper", "Dossiers",
        ],
        Msg::Files => [
            "pliki", "files", "Dateien", "archivos", "failai", "faili", "failid", "filer", "fichiers",
        ],
        Msg::Marked => [
            "zaznaczone",
            "marked",
            "markiert",
            "marcados",
            "pažymėti",
            "atzīmēti",
            "märgitud",
            "merket",
            "marqués",
        ],
        Msg::Free => [
            "wolne", "free", "frei", "libre", "laisva", "brīvs", "vaba", "ledig", "libre",
        ],
        Msg::Trash => [
            "Kosz",
            "Trash",
            "Papierkorb",
            "Papelera",
            "Šiukšlinė",
            "Miskaste",
            "Prügikast",
            "Papirkurv",
            "Corbeille",
        ],
        Msg::Keys => [
            "Enter = tak, Esc = anuluj",
            "Enter = yes, Esc = cancel",
            "Enter = ja, Esc = abbrechen",
            "Enter = sí, Esc = cancelar",
            "Enter = taip, Esc = atšaukti",
            "Enter = jā, Esc = atcelt",
            "Enter = jah, Esc = loobu",
            "Enter = ja, Esc = avbryt",
            "Entrée = oui, Échap = annuler",
        ],
    })
}

/// `bytes` for people: "512 B", "1,4 MB" (decimal units, the decimal comma where the
/// language writes one).
pub fn size(lang: Lang, bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1000.0;
    let mut unit = 0;
    while v >= 999.95 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    let text = if v < 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    };
    let text = if lang == Lang::En {
        text
    } else {
        text.replace('.', ",")
    };
    format!("{text} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(Lang::En, 0), "0 B");
        assert_eq!(size(Lang::En, 999), "999 B");
        assert_eq!(size(Lang::En, 1400), "1.4 kB");
        assert_eq!(size(Lang::Pl, 1_400_000), "1,4 MB");
        assert_eq!(size(Lang::En, 999_960), "1.0 MB");
        assert_eq!(size(Lang::En, 250_000_000_000), "250 GB");
    }
}
