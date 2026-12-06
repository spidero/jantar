//! The user interface language (Polish or English), shared by the shell and jantar-settings.

use chrono::Datelike;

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
    match lang {
        Lang::Pl => PL[m0 as usize % 12],
        Lang::En => EN[m0 as usize % 12],
    }
}

/// "sobota, 5 grudnia 2026" / "Saturday, 5 December 2026" (the calendar, the locker).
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
    }
}
