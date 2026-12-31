//! Text selected in the viewer: where a selection starts and ends, which character is under
//! the pointer, and the file's own text for what the screen shows shortened.

use std::collections::HashMap;

use jantar_ui::{Style, Text};

/// A place between two characters: the line (its index) and the byte in it, as shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub at: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Where it was started; the other end follows the pointer.
    pub from: Pos,
    pub to: Pos,
    /// The file it is in, of two compared (0 left, 1 right).
    pub side: usize,
}

impl Selection {
    pub fn ordered(&self) -> (Pos, Pos) {
        (self.from.min(self.to), self.from.max(self.to))
    }

    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    /// The bytes selected of line `i`, `len` long.
    pub fn of_line(&self, i: usize, len: usize) -> Option<(usize, usize)> {
        let (a, b) = self.ordered();
        if i < a.line || i > b.line {
            return None;
        }
        let start = if i == a.line { a.at.min(len) } else { 0 };
        let end = if i == b.line { b.at.min(len) } else { len };
        Some((start, end))
    }
}

/// The file's own lines where the shown ones differ from them (tabs widened, a long line
/// cut), by the index of the line shown.
pub type Originals = HashMap<usize, String>;

/// How a tab is shown.
pub const TAB: &str = "    ";

/// `line` with its tabs widened.
pub fn widen(line: &str) -> String {
    line.replace('\t', TAB)
}

/// The byte of `original` shown at byte `at` of `shown`. A tab counts as selected when its
/// first column is; the end of a cut line is the end of the whole one.
fn original_at(original: &str, shown: &str, at: usize) -> usize {
    if at >= shown.len() {
        return original.len();
    }
    let mut seen = 0;
    for (i, c) in original.char_indices() {
        if seen >= at {
            return i;
        }
        seen += if c == '\t' { TAB.len() } else { c.len_utf8() };
    }
    original.len()
}

/// Bytes `a..b` of the line `shown` as the file has them.
pub fn piece<'a>(original: Option<&'a String>, shown: &'a str, a: usize, b: usize) -> &'a str {
    match original {
        Some(o) => {
            let (a, b) = (original_at(o, shown, a), original_at(o, shown, b));
            o.get(a..b.max(a)).unwrap_or_default()
        }
        None => shown.get(a..b).unwrap_or_default(),
    }
}

/// The word around byte `at` (a run of letters, digits and "_"), or the one character there.
pub fn word(line: &str, at: usize) -> (usize, usize) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let (before, after) = line.split_at(at.min(line.len()));
    let start = before
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_word(c))
        .last()
        .map_or(before.len(), |(i, _)| i);
    let end = before.len()
        + after
            .char_indices()
            .find(|&(_, c)| !is_word(c))
            .map_or(after.len(), |(i, _)| i);
    if start == end {
        return (start, end + after.chars().next().map_or(0, char::len_utf8));
    }
    (start, end)
}

/// How wide `line` is drawn, spaces at its end included.
pub fn width(text: &mut Text, line: &str, style: &Style) -> u32 {
    if line.is_empty() {
        return 0;
    }
    let with = text.measure(&format!("{line}|"), style).0;
    with.saturating_sub(text.measure("|", style).0)
}

/// The byte of `line` nearest to `x` px from its start (a binary search: every measurement
/// shapes the text again).
pub fn nearest(text: &mut Text, line: &str, style: &Style, x: i32) -> usize {
    let Ok(x) = u32::try_from(x) else { return 0 };
    let ends: Vec<usize> = line.char_indices().map(|(i, _)| i).chain([line.len()]).collect();
    // The last place that is not right of `x`.
    let (mut lo, mut hi) = (0, ends.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(text, &line[..ends[mid]], style) <= x {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let Some(&next) = ends.get(lo + 1) else {
        return ends[lo];
    };
    let left = width(text, &line[..ends[lo]], style);
    let right = width(text, &line[..next], style);
    if x - left.min(x) > right.saturating_sub(x) {
        next
    } else {
        ends[lo]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_s_own_text_is_taken() {
        let file = "\ta\tż".to_string();
        let shown = widen(&file);
        assert_eq!(shown, "    a    ż");
        assert_eq!(piece(Some(&file), &shown, 0, shown.len()), "\ta\tż");
        assert_eq!(piece(Some(&file), &shown, 4, 5), "a");
        assert_eq!(piece(Some(&file), &shown, 5, 9), "\t");
        assert_eq!(piece(None, "abc", 1, 2), "b");
        // A line cut on screen: selected to its end, it is whole.
        let long = "x".repeat(20);
        assert_eq!(piece(Some(&long), "xxxxx…", 0, "xxxxx…".len()), long);
        assert_eq!(piece(Some(&long), "xxxxx…", 0, 3), "xxx");
    }

    #[test]
    fn words() {
        assert_eq!(word("ala ma_2 żółwie.", 5), (4, 8));
        let line = "ala żółwie.";
        assert_eq!(word(line, 6), (4, line.len() - 1));
        assert_eq!(word(line, 3), (0, 3));
        assert_eq!(word("a  b", 2), (2, 3));
        assert_eq!(word("", 0), (0, 0));
    }

    #[test]
    fn selected_part_of_a_line() {
        let s = Selection {
            from: Pos { line: 3, at: 2 },
            to: Pos { line: 1, at: 4 },
            side: 0,
        };
        assert_eq!(s.of_line(0, 9), None);
        assert_eq!(s.of_line(1, 9), Some((4, 9)));
        assert_eq!(s.of_line(2, 9), Some((0, 9)));
        assert_eq!(s.of_line(3, 9), Some((0, 2)));
    }

    #[test]
    fn the_place_under_the_pointer() {
        let mut text = Text::new();
        let style = Style {
            font: "monospace",
            px: 16.0,
            color: jantar_config::Color::rgb(0, 0, 0),
        };
        let line = "ab  żółw";
        for (i, _) in line.char_indices().chain([(line.len(), ' ')]) {
            let x = width(&mut text, &line[..i], &style) as i32;
            assert_eq!(nearest(&mut text, line, &style, x), i);
        }
        assert_eq!(nearest(&mut text, line, &style, -5), 0);
        assert_eq!(nearest(&mut text, line, &style, 9999), line.len());
    }
}
