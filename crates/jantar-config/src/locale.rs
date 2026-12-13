//! The user interface language, shared by the shell, jantar-settings and jantar-lock.

use chrono::Datelike;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Pl,
    En,
    De,
    Es,
    Lt,
    Lv,
    Et,
    Nb,
    Fr,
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

    /// "pl", "pl_PL.UTF-8", "de_AT@euro" -> its language; one without texts -> English.
    pub fn from_locale(locale: &str) -> Self {
        let lang = locale.split(['_', '.', '@']).next().unwrap_or("");
        match lang.to_ascii_lowercase().as_str() {
            "pl" => Lang::Pl,
            "de" => Lang::De,
            "es" => Lang::Es,
            "lt" => Lang::Lt,
            "lv" => Lang::Lv,
            "et" => Lang::Et,
            // Bokmål for every Norwegian locale ("no" is the old code, Nynorsk has no texts).
            "nb" | "no" | "nn" => Lang::Nb,
            "fr" => Lang::Fr,
            _ => Lang::En,
        }
    }

    /// Pick this language's text from `[pl, en, de, es, lt, lv, et, nb, fr]` (the order of
    /// the variants).
    pub fn pick<T: Copy>(self, texts: [T; 9]) -> T {
        texts[self as usize]
    }

    /// The language's ISO 639-1 code.
    pub fn code(self) -> &'static str {
        self.pick(["pl", "en", "de", "es", "lt", "lv", "et", "nb", "fr"])
    }
}

pub fn month_name(lang: Lang, m0: u32) -> &'static str {
    const PL: [&str; 12] = [
        "Styczeń",
        "Luty",
        "Marzec",
        "Kwiecień",
        "Maj",
        "Czerwiec",
        "Lipiec",
        "Sierpień",
        "Wrzesień",
        "Październik",
        "Listopad",
        "Grudzień",
    ];
    const EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const DE: [&str; 12] = [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ];
    const ES: [&str; 12] = [
        "Enero",
        "Febrero",
        "Marzo",
        "Abril",
        "Mayo",
        "Junio",
        "Julio",
        "Agosto",
        "Septiembre",
        "Octubre",
        "Noviembre",
        "Diciembre",
    ];
    const LT: [&str; 12] = [
        "Sausis",
        "Vasaris",
        "Kovas",
        "Balandis",
        "Gegužė",
        "Birželis",
        "Liepa",
        "Rugpjūtis",
        "Rugsėjis",
        "Spalis",
        "Lapkritis",
        "Gruodis",
    ];
    const LV: [&str; 12] = [
        "Janvāris",
        "Februāris",
        "Marts",
        "Aprīlis",
        "Maijs",
        "Jūnijs",
        "Jūlijs",
        "Augusts",
        "Septembris",
        "Oktobris",
        "Novembris",
        "Decembris",
    ];
    const ET: [&str; 12] = [
        "Jaanuar",
        "Veebruar",
        "Märts",
        "Aprill",
        "Mai",
        "Juuni",
        "Juuli",
        "August",
        "September",
        "Oktoober",
        "November",
        "Detsember",
    ];
    const NB: [&str; 12] = [
        "Januar",
        "Februar",
        "Mars",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Desember",
    ];
    const FR: [&str; 12] = [
        "Janvier",
        "Février",
        "Mars",
        "Avril",
        "Mai",
        "Juin",
        "Juillet",
        "Août",
        "Septembre",
        "Octobre",
        "Novembre",
        "Décembre",
    ];
    lang.pick([PL, EN, DE, ES, LT, LV, ET, NB, FR])[m0 as usize % 12]
}

/// "sobota, 5 grudnia 2026", "Saturday, 5 December 2026", "Samstag, 5. Dezember 2026",
/// "sábado, 5 de diciembre de 2026" (the calendar, the locker).
pub fn full_date(lang: Lang, d: chrono::NaiveDate) -> String {
    const PL_DAYS: [&str; 7] = [
        "poniedziałek",
        "wtorek",
        "środa",
        "czwartek",
        "piątek",
        "sobota",
        "niedziela",
    ];
    // Polish months after a day number take the genitive.
    const PL_MONTHS: [&str; 12] = [
        "stycznia",
        "lutego",
        "marca",
        "kwietnia",
        "maja",
        "czerwca",
        "lipca",
        "sierpnia",
        "września",
        "października",
        "listopada",
        "grudnia",
    ];
    const EN_DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    const DE_DAYS: [&str; 7] = [
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
        "Sonntag",
    ];
    const ES_DAYS: [&str; 7] = [
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábado",
        "domingo",
    ];
    const LT_DAYS: [&str; 7] = [
        "pirmadienis",
        "antradienis",
        "trečiadienis",
        "ketvirtadienis",
        "penktadienis",
        "šeštadienis",
        "sekmadienis",
    ];
    // Lithuanian months after a day number take the genitive.
    const LT_MONTHS: [&str; 12] = [
        "sausio",
        "vasario",
        "kovo",
        "balandžio",
        "gegužės",
        "birželio",
        "liepos",
        "rugpjūčio",
        "rugsėjo",
        "spalio",
        "lapkričio",
        "gruodžio",
    ];
    const LV_DAYS: [&str; 7] = [
        "pirmdiena",
        "otrdiena",
        "trešdiena",
        "ceturtdiena",
        "piektdiena",
        "sestdiena",
        "svētdiena",
    ];
    const ET_DAYS: [&str; 7] = [
        "esmaspäev",
        "teisipäev",
        "kolmapäev",
        "neljapäev",
        "reede",
        "laupäev",
        "pühapäev",
    ];
    const NB_DAYS: [&str; 7] = [
        "mandag", "tirsdag", "onsdag", "torsdag", "fredag", "lørdag", "søndag",
    ];
    const FR_DAYS: [&str; 7] = [
        "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche",
    ];
    let wd = d.weekday().num_days_from_monday() as usize;
    match lang {
        Lang::Pl => format!(
            "{}, {} {} {}",
            PL_DAYS[wd],
            d.day(),
            PL_MONTHS[d.month0() as usize],
            d.year()
        ),
        Lang::En => format!(
            "{}, {} {} {}",
            EN_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()),
            d.year()
        ),
        Lang::De => format!(
            "{}, {}. {} {}",
            DE_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()),
            d.year()
        ),
        Lang::Es => format!(
            "{}, {} de {} de {}",
            ES_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()).to_lowercase(),
            d.year()
        ),
        Lang::Lt => format!(
            "{}, {} m. {} {} d.",
            LT_DAYS[wd],
            d.year(),
            LT_MONTHS[d.month0() as usize],
            d.day()
        ),
        Lang::Lv => format!(
            "{}, {}. gada {}. {}",
            LV_DAYS[wd],
            d.year(),
            d.day(),
            month_name(lang, d.month0()).to_lowercase()
        ),
        Lang::Et => format!(
            "{}, {}. {} {}",
            ET_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()).to_lowercase(),
            d.year()
        ),
        Lang::Nb => format!(
            "{} {}. {} {}",
            NB_DAYS[wd],
            d.day(),
            month_name(lang, d.month0()).to_lowercase(),
            d.year()
        ),
        // "1er" for the first of the month, as French writes it.
        Lang::Fr => format!(
            "{} {}{} {} {}",
            FR_DAYS[wd],
            d.day(),
            if d.day() == 1 { "er" } else { "" },
            month_name(lang, d.month0()).to_lowercase(),
            d.year()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Lang, full_date};
    #[test]
    fn full_dates_read_naturally() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).expect("date");
        assert_eq!(full_date(Lang::Pl, d), "sobota, 5 grudnia 2026");
        assert_eq!(full_date(Lang::En, d), "Saturday, 5 December 2026");
        assert_eq!(full_date(Lang::De, d), "Samstag, 5. Dezember 2026");
        assert_eq!(full_date(Lang::Es, d), "sábado, 5 de diciembre de 2026");
        assert_eq!(full_date(Lang::Lt, d), "šeštadienis, 2026 m. gruodžio 5 d.");
        assert_eq!(full_date(Lang::Lv, d), "sestdiena, 2026. gada 5. decembris");
        assert_eq!(full_date(Lang::Et, d), "laupäev, 5. detsember 2026");
        assert_eq!(full_date(Lang::Nb, d), "lørdag 5. desember 2026");
        assert_eq!(full_date(Lang::Fr, d), "samedi 5 décembre 2026");
        let first = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).expect("date");
        assert_eq!(full_date(Lang::Fr, first), "mardi 1er décembre 2026");
    }

    #[test]
    fn locale_names() {
        assert_eq!(Lang::from_locale("pl_PL.UTF-8"), Lang::Pl);
        assert_eq!(Lang::from_locale("pl"), Lang::Pl);
        assert_eq!(Lang::from_locale("PL_pl@euro"), Lang::Pl);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("C"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
        assert_eq!(Lang::from_locale("plt_XX"), Lang::En);
        assert_eq!(Lang::from_locale("de_AT.UTF-8"), Lang::De);
        assert_eq!(Lang::from_locale("es_MX"), Lang::Es);
        assert_eq!(Lang::from_locale("lt_LT.UTF-8"), Lang::Lt);
        assert_eq!(Lang::from_locale("lv_LV.UTF-8"), Lang::Lv);
        assert_eq!(Lang::from_locale("et_EE.UTF-8"), Lang::Et);
        assert_eq!(Lang::from_locale("nb_NO.UTF-8"), Lang::Nb);
        assert_eq!(Lang::from_locale("no_NO"), Lang::Nb);
        assert_eq!(Lang::from_locale("fr_CA.UTF-8"), Lang::Fr);
    }
}
