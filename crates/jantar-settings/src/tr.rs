//! Texts of the settings window in Polish and English.

use jantar_config::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Title,
    Wallpaper,
    Mode,
    Single,
    Slideshow,
    ImageFile,
    ImageHint,
    Directory,
    DirHint,
    Interval,
    Transition,
    Crossfade,
    NoTransition,
    TransitionTime,
    Shuffle,
    Fit,
    FitFill,
    FitFit,
    FitCenter,
    FitTile,
    Color,
    Saved,
    BadColor,
    NoFile,
    NoDir,
    BadInterval,
    NoImages,
    Choose,
    ChooseImage,
    ChooseDir,
    Images,
    NoPortal,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    use Msg::*;
    let (pl, en) = match msg {
        Title => ("Jantar — ustawienia", "Jantar — settings"),
        Wallpaper => ("Tapeta", "Wallpaper"),
        Mode => ("Tryb", "Mode"),
        Single => ("Jeden obraz", "Single image"),
        Slideshow => ("Pokaz slajdów", "Slideshow"),
        ImageFile => ("Plik obrazu", "Image file"),
        ImageHint => (
            "~/Obrazy/tapeta.jpg (puste = sam kolor)",
            "~/Pictures/wallpaper.jpg (empty = color only)",
        ),
        Directory => ("Katalog", "Directory"),
        DirHint => ("puste = ", "empty = "),
        Interval => ("Zmiana co", "Change every"),
        Transition => ("Przejście", "Transition"),
        Crossfade => ("Przenikanie", "Crossfade"),
        NoTransition => ("Bez przejścia", "None"),
        TransitionTime => ("Czas przejścia", "Transition time"),
        Shuffle => ("Losowa kolejność", "Random order"),
        Fit => ("Dopasowanie", "Fit"),
        FitFill => ("Wypełnij (przytnij)", "Fill (crop)"),
        FitFit => ("Dopasuj (cały obraz)", "Fit (whole image)"),
        FitCenter => ("Wyśrodkuj", "Center"),
        FitTile => ("Kafelki", "Tile"),
        Color => ("Kolor tła", "Background color"),
        Saved => (
            "Zapisano — pulpit już się zmienił.",
            "Saved — the desktop has changed.",
        ),
        BadColor => ("Kolor w postaci #rrggbb", "Color as #rrggbb"),
        NoFile => ("Nie ma takiego pliku", "No such file"),
        NoDir => ("Nie ma takiego katalogu", "No such directory"),
        BadInterval => ("Np. 30s, 10m albo 1h", "E.g. 30s, 10m or 1h"),
        NoImages => ("Brak obrazów (jpg, png, webp) w", "No images (jpg, png, webp) in"),
        Choose => ("Wybierz…", "Choose…"),
        ChooseImage => ("Wybierz tapetę", "Choose a wallpaper"),
        ChooseDir => ("Wybierz katalog z tapetami", "Choose the wallpaper directory"),
        Images => ("Obrazy", "Images"),
        NoPortal => (
            "Okno wyboru plików niedostępne (xdg-desktop-portal), wpisz ścieżkę",
            "File dialog unavailable (xdg-desktop-portal), type the path",
        ),
    };
    match lang {
        Lang::Pl => pl,
        Lang::En => en,
    }
}
