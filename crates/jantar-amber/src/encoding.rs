//! The encodings the viewer reads text in: UTF-8 and UTF-16, and the one-byte ones old
//! Windows and DOS files of our languages come in. Each of those is its upper half.

use jantar_config::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Cp1250,
    Iso8859_2,
    Cp852,
    Cp1252,
    Cp1257,
    Cp1251,
}

/// In the order the viewer goes through them.
pub const ALL: [Encoding; 9] = [
    Encoding::Utf8,
    Encoding::Cp1250,
    Encoding::Iso8859_2,
    Encoding::Cp852,
    Encoding::Cp1252,
    Encoding::Cp1257,
    Encoding::Cp1251,
    Encoding::Utf16Le,
    Encoding::Utf16Be,
];

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Cp1250 => "Windows-1250",
            Encoding::Iso8859_2 => "ISO 8859-2",
            Encoding::Cp852 => "DOS 852",
            Encoding::Cp1252 => "Windows-1252",
            Encoding::Cp1257 => "Windows-1257",
            Encoding::Cp1251 => "Windows-1251",
        }
    }

    pub fn next(self) -> Self {
        let at = ALL.iter().position(|e| *e == self).unwrap_or(0);
        ALL[(at + 1) % ALL.len()]
    }

    /// What old Windows programs wrote in this language.
    pub fn windows(lang: Lang) -> Self {
        match lang {
            Lang::Pl => Encoding::Cp1250,
            Lang::Lt | Lang::Lv | Lang::Et => Encoding::Cp1257,
            _ => Encoding::Cp1252,
        }
    }

    pub fn decode(self, data: &[u8]) -> String {
        let table = match self {
            Encoding::Utf8 => {
                let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
                return String::from_utf8_lossy(data).into_owned();
            }
            Encoding::Utf16Le => return utf16(data, u16::from_le_bytes),
            Encoding::Utf16Be => return utf16(data, u16::from_be_bytes),
            Encoding::Cp1250 => &CP1250,
            Encoding::Iso8859_2 => &ISO_8859_2,
            Encoding::Cp852 => &CP852,
            Encoding::Cp1252 => &CP1252,
            Encoding::Cp1257 => &CP1257,
            Encoding::Cp1251 => &CP1251,
        };
        data.iter()
            .map(|&b| match b {
                0..=0x7f => char::from(b),
                _ => table[usize::from(b) - 0x80],
            })
            .collect()
    }

    /// What `data` (a text's start) seems to be in: a byte order mark or valid UTF-8
    /// says it for sure, the rest is a guess by the language.
    pub fn guess(data: &[u8], lang: Lang) -> Self {
        if data.starts_with(&[0xff, 0xfe]) {
            return Encoding::Utf16Le;
        }
        if data.starts_with(&[0xfe, 0xff]) {
            return Encoding::Utf16Be;
        }
        match std::str::from_utf8(data) {
            Ok(_) => return Encoding::Utf8,
            // Only the last character is cut by reading a part of the file.
            Err(e) if e.error_len().is_none() => return Encoding::Utf8,
            Err(_) => {}
        }
        let windows = Self::windows(lang);
        if windows == Encoding::Cp1250 {
            // ą ś ź are elsewhere in ISO 8859-2, where 0x80..0xa0 are not letters.
            let count = |bytes: &[u8]| data.iter().filter(|b| bytes.contains(b)).count();
            let iso = count(&[0xb1, 0xb6, 0xbc, 0xa6, 0xac]);
            let win = count(&[0xb9, 0x9c, 0x9f, 0x8c, 0x8f]);
            if iso > win {
                return Encoding::Iso8859_2;
            }
        }
        windows
    }
}

/// Whether `data` starts as UTF-16 text (with its byte order mark).
pub fn is_utf16(data: &[u8]) -> bool {
    data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff])
}

fn utf16(data: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = data.as_chunks::<2>().0.iter().map(|&b| unit(b));
    let text: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    text.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(text)
}

#[rustfmt::skip]
const CP1250: [char; 128] = [
    '€', '\u{fffd}', '‚', '\u{fffd}', '„', '…', '†', '‡', '\u{fffd}', '‰', 'Š', '‹', 'Ś', 'Ť', 'Ž', 'Ź',
    '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '\u{fffd}', '™', 'š', '›', 'ś', 'ť', 'ž', 'ź',
    '\u{a0}', 'ˇ', '˘', 'Ł', '¤', 'Ą', '¦', '§', '¨', '©', 'Ş', '«', '¬', '\u{ad}', '®', 'Ż',
    '°', '±', '˛', 'ł', '´', 'µ', '¶', '·', '¸', 'ą', 'ş', '»', 'Ľ', '˝', 'ľ', 'ż',
    'Ŕ', 'Á', 'Â', 'Ă', 'Ä', 'Ĺ', 'Ć', 'Ç', 'Č', 'É', 'Ę', 'Ë', 'Ě', 'Í', 'Î', 'Ď',
    'Đ', 'Ń', 'Ň', 'Ó', 'Ô', 'Ő', 'Ö', '×', 'Ř', 'Ů', 'Ú', 'Ű', 'Ü', 'Ý', 'Ţ', 'ß',
    'ŕ', 'á', 'â', 'ă', 'ä', 'ĺ', 'ć', 'ç', 'č', 'é', 'ę', 'ë', 'ě', 'í', 'î', 'ď',
    'đ', 'ń', 'ň', 'ó', 'ô', 'ő', 'ö', '÷', 'ř', 'ů', 'ú', 'ű', 'ü', 'ý', 'ţ', '˙',
];

#[rustfmt::skip]
const ISO_8859_2: [char; 128] = [
    '\u{80}', '\u{81}', '\u{82}', '\u{83}', '\u{84}', '\u{85}', '\u{86}', '\u{87}', '\u{88}', '\u{89}', '\u{8a}', '\u{8b}', '\u{8c}', '\u{8d}', '\u{8e}', '\u{8f}',
    '\u{90}', '\u{91}', '\u{92}', '\u{93}', '\u{94}', '\u{95}', '\u{96}', '\u{97}', '\u{98}', '\u{99}', '\u{9a}', '\u{9b}', '\u{9c}', '\u{9d}', '\u{9e}', '\u{9f}',
    '\u{a0}', 'Ą', '˘', 'Ł', '¤', 'Ľ', 'Ś', '§', '¨', 'Š', 'Ş', 'Ť', 'Ź', '\u{ad}', 'Ž', 'Ż',
    '°', 'ą', '˛', 'ł', '´', 'ľ', 'ś', 'ˇ', '¸', 'š', 'ş', 'ť', 'ź', '˝', 'ž', 'ż',
    'Ŕ', 'Á', 'Â', 'Ă', 'Ä', 'Ĺ', 'Ć', 'Ç', 'Č', 'É', 'Ę', 'Ë', 'Ě', 'Í', 'Î', 'Ď',
    'Đ', 'Ń', 'Ň', 'Ó', 'Ô', 'Ő', 'Ö', '×', 'Ř', 'Ů', 'Ú', 'Ű', 'Ü', 'Ý', 'Ţ', 'ß',
    'ŕ', 'á', 'â', 'ă', 'ä', 'ĺ', 'ć', 'ç', 'č', 'é', 'ę', 'ë', 'ě', 'í', 'î', 'ď',
    'đ', 'ń', 'ň', 'ó', 'ô', 'ő', 'ö', '÷', 'ř', 'ů', 'ú', 'ű', 'ü', 'ý', 'ţ', '˙',
];

#[rustfmt::skip]
const CP852: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'ů', 'ć', 'ç', 'ł', 'ë', 'Ő', 'ő', 'î', 'Ź', 'Ä', 'Ć',
    'É', 'Ĺ', 'ĺ', 'ô', 'ö', 'Ľ', 'ľ', 'Ś', 'ś', 'Ö', 'Ü', 'Ť', 'ť', 'Ł', '×', 'č',
    'á', 'í', 'ó', 'ú', 'Ą', 'ą', 'Ž', 'ž', 'Ę', 'ę', '¬', 'ź', 'Č', 'ş', '«', '»',
    '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'Ě', 'Ş', '╣', '║', '╗', '╝', 'Ż', 'ż', '┐',
    '└', '┴', '┬', '├', '─', '┼', 'Ă', 'ă', '╚', '╔', '╩', '╦', '╠', '═', '╬', '¤',
    'đ', 'Đ', 'Ď', 'Ë', 'ď', 'Ň', 'Í', 'Î', 'ě', '┘', '┌', '█', '▄', 'Ţ', 'Ů', '▀',
    'Ó', 'ß', 'Ô', 'Ń', 'ń', 'ň', 'Š', 'š', 'Ŕ', 'Ú', 'ŕ', 'Ű', 'ý', 'Ý', 'ţ', '´',
    '\u{ad}', '˝', '˛', 'ˇ', '˘', '§', '÷', '¸', '°', '¨', '˙', 'ű', 'Ř', 'ř', '■', '\u{a0}',
];

#[rustfmt::skip]
const CP1252: [char; 128] = [
    '€', '\u{fffd}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{fffd}', 'Ž', '\u{fffd}',
    '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{fffd}', 'ž', 'Ÿ',
    '\u{a0}', '¡', '¢', '£', '¤', '¥', '¦', '§', '¨', '©', 'ª', '«', '¬', '\u{ad}', '®', '¯',
    '°', '±', '²', '³', '´', 'µ', '¶', '·', '¸', '¹', 'º', '»', '¼', '½', '¾', '¿',
    'À', 'Á', 'Â', 'Ã', 'Ä', 'Å', 'Æ', 'Ç', 'È', 'É', 'Ê', 'Ë', 'Ì', 'Í', 'Î', 'Ï',
    'Ð', 'Ñ', 'Ò', 'Ó', 'Ô', 'Õ', 'Ö', '×', 'Ø', 'Ù', 'Ú', 'Û', 'Ü', 'Ý', 'Þ', 'ß',
    'à', 'á', 'â', 'ã', 'ä', 'å', 'æ', 'ç', 'è', 'é', 'ê', 'ë', 'ì', 'í', 'î', 'ï',
    'ð', 'ñ', 'ò', 'ó', 'ô', 'õ', 'ö', '÷', 'ø', 'ù', 'ú', 'û', 'ü', 'ý', 'þ', 'ÿ',
];

#[rustfmt::skip]
const CP1257: [char; 128] = [
    '€', '\u{fffd}', '‚', '\u{fffd}', '„', '…', '†', '‡', '\u{fffd}', '‰', '\u{fffd}', '‹', '\u{fffd}', '¨', 'ˇ', '¸',
    '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '\u{fffd}', '™', '\u{fffd}', '›', '\u{fffd}', '¯', '˛', '\u{fffd}',
    '\u{a0}', '\u{fffd}', '¢', '£', '¤', '\u{fffd}', '¦', '§', 'Ø', '©', 'Ŗ', '«', '¬', '\u{ad}', '®', 'Æ',
    '°', '±', '²', '³', '´', 'µ', '¶', '·', 'ø', '¹', 'ŗ', '»', '¼', '½', '¾', 'æ',
    'Ą', 'Į', 'Ā', 'Ć', 'Ä', 'Å', 'Ę', 'Ē', 'Č', 'É', 'Ź', 'Ė', 'Ģ', 'Ķ', 'Ī', 'Ļ',
    'Š', 'Ń', 'Ņ', 'Ó', 'Ō', 'Õ', 'Ö', '×', 'Ų', 'Ł', 'Ś', 'Ū', 'Ü', 'Ż', 'Ž', 'ß',
    'ą', 'į', 'ā', 'ć', 'ä', 'å', 'ę', 'ē', 'č', 'é', 'ź', 'ė', 'ģ', 'ķ', 'ī', 'ļ',
    'š', 'ń', 'ņ', 'ó', 'ō', 'õ', 'ö', '÷', 'ų', 'ł', 'ś', 'ū', 'ü', 'ż', 'ž', '˙',
];

#[rustfmt::skip]
const CP1251: [char; 128] = [
    'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ',
    'ђ', '‘', '’', '“', '”', '•', '–', '—', '\u{fffd}', '™', 'љ', '›', 'њ', 'ќ', 'ћ', 'џ',
    '\u{a0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{ad}', '®', 'Ї',
    '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
    'А', 'Б', 'В', 'Г', 'Д', 'Е', 'Ж', 'З', 'И', 'Й', 'К', 'Л', 'М', 'Н', 'О', 'П',
    'Р', 'С', 'Т', 'У', 'Ф', 'Х', 'Ц', 'Ч', 'Ш', 'Щ', 'Ъ', 'Ы', 'Ь', 'Э', 'Ю', 'Я',
    'а', 'б', 'в', 'г', 'д', 'е', 'ж', 'з', 'и', 'й', 'к', 'л', 'м', 'н', 'о', 'п',
    'р', 'с', 'т', 'у', 'ф', 'х', 'ц', 'ч', 'ш', 'щ', 'ъ', 'ы', 'ь', 'э', 'ю', 'я',
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polish_in_every_encoding() {
        let text = "Zażółć gęślą jaźń";
        let cp1250 = b"Za\xbf\xf3\xb3\xe6 g\xea\x9cl\xb9 ja\x9f\xf1";
        let iso = b"Za\xbf\xf3\xb3\xe6 g\xea\xb6l\xb1 ja\xbc\xf1";
        let dos = b"Za\xbe\xa2\x88\x86 g\xa9\x98l\xa5 ja\xab\xe4";
        assert_eq!(Encoding::Cp1250.decode(cp1250), text);
        assert_eq!(Encoding::Iso8859_2.decode(iso), text);
        assert_eq!(Encoding::Cp852.decode(dos), text);
        assert_eq!(Encoding::guess(cp1250, Lang::Pl), Encoding::Cp1250);
        assert_eq!(Encoding::guess(iso, Lang::Pl), Encoding::Iso8859_2);
        assert_eq!(Encoding::guess(text.as_bytes(), Lang::Pl), Encoding::Utf8);
        // Cut in the middle of the last letter: still UTF-8.
        let cut = &text.as_bytes()[..text.len() - 1];
        assert_eq!(Encoding::guess(cut, Lang::Pl), Encoding::Utf8);
        assert_eq!(Encoding::guess(b"\xe9t\xe9", Lang::Fr), Encoding::Cp1252);
    }

    #[test]
    fn utf16_with_its_mark() {
        let mut data = vec![0xff, 0xfe];
        data.extend("żó".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(is_utf16(&data));
        assert_eq!(Encoding::guess(&data, Lang::En), Encoding::Utf16Le);
        assert_eq!(Encoding::Utf16Le.decode(&data), "żó");
    }

    #[test]
    fn next_goes_through_all() {
        let mut e = Encoding::Utf8;
        for _ in 0..ALL.len() {
            e = e.next();
        }
        assert_eq!(e, Encoding::Utf8);
    }
}
