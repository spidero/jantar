//! The calculator in the application menu's search: `12*7`, `(3+4)/2`, `100+23%`, `2^10`,
//! `sqrt(2)`. A text that is not a whole calculation gives nothing, so names of programs
//! are searched as usual.

/// Parentheses and signs nested deeper are refused (the parser calls itself).
const DEPTH: u32 = 32;

/// The result of `text`, written for a language with a decimal comma or point (`comma`);
/// `None` when it is no calculation (a number alone is none, unless after "=").
pub fn result(text: &str, comma: bool) -> Option<String> {
    let text = text.trim();
    let (text, forced) = match text.strip_prefix('=') {
        Some(rest) => (rest, true),
        None => (text.strip_suffix('=').unwrap_or(text), false),
    };
    let mut p = Parser {
        chars: text.chars().collect(),
        at: 0,
        comma,
        operations: 0,
        depth: 0,
    };
    let value = p.sum()?;
    p.space();
    if p.at < p.chars.len() || (p.operations == 0 && !forced) || !value.is_finite() {
        return None;
    }
    let shown = write(value);
    Some(if comma { shown.replace('.', ",") } else { shown })
}

/// Up to 12 digits, without the noise of binary fractions (0.1 + 0.2).
fn write(v: f64) -> String {
    let size = v.abs();
    if size != 0.0 && !(1e-6..1e15).contains(&size) {
        let s = format!("{v:.11e}");
        let (digits, exp) = s.split_once('e').unwrap_or((&s, "0"));
        return format!("{}e{exp}", trim(digits));
    }
    let whole = if size < 1.0 {
        1
    } else {
        size.log10().floor() as usize + 1
    };
    let s = format!("{v:.*}", 12usize.saturating_sub(whole));
    let s = trim(&s);
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn trim(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    comma: bool,
    operations: u32,
    depth: u32,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    /// The next operator when it is one of `ops`.
    fn operator(&mut self, ops: &[char]) -> Option<char> {
        self.space();
        let c = self.peek().filter(|c| ops.contains(c))?;
        self.at += 1;
        self.operations += 1;
        Some(c)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?.0;
        while let Some(op) = self.operator(&['+', '-', '−', '–']) {
            let (right, percent) = self.product()?;
            // "100+23%" adds 23% of the 100.
            let right = if percent { value * right } else { right };
            if op == '+' {
                value += right;
            } else {
                value -= right;
            }
        }
        Some(value)
    }

    /// A product, and whether it is only a percentage ("23%").
    fn product(&mut self) -> Option<(f64, bool)> {
        let (mut value, mut percent) = self.signed()?;
        while let Some(op) = self.operator(&['*', '×', '·', 'x', '/', ':', '÷']) {
            // "**" is a power, taken by `power`.
            let right = self.signed()?.0;
            percent = false;
            if matches!(op, '/' | ':' | '÷') {
                value /= right;
            } else {
                value *= right;
            }
        }
        Some((value, percent))
    }

    fn signed(&mut self) -> Option<(f64, bool)> {
        self.space();
        self.depth += 1;
        if self.depth > DEPTH {
            return None;
        }
        let out = match self.peek()? {
            '-' | '−' | '–' => {
                self.at += 1;
                self.signed().map(|(v, p)| (-v, p))
            }
            '+' => {
                self.at += 1;
                self.signed()
            }
            _ => self.power(),
        };
        self.depth -= 1;
        out
    }

    fn power(&mut self) -> Option<(f64, bool)> {
        let base = self.value()?;
        self.space();
        if self.peek() == Some('%') {
            self.at += 1;
            return Some((base / 100.0, true));
        }
        let double = self.peek() == Some('*') && self.chars.get(self.at + 1) == Some(&'*');
        if double || self.peek() == Some('^') {
            self.at += if double { 2 } else { 1 };
            self.operations += 1;
            // From the right: 2^3^2 is 2^9.
            return Some((base.powf(self.signed()?.0), false));
        }
        Some((base, false))
    }

    fn value(&mut self) -> Option<f64> {
        self.space();
        match self.peek()? {
            '(' => {
                self.at += 1;
                let v = self.sum()?;
                self.space();
                (self.peek()? == ')').then_some(())?;
                self.at += 1;
                Some(v)
            }
            '√' => {
                self.at += 1;
                self.operations += 1;
                Some(self.value()?.sqrt())
            }
            'π' => {
                self.at += 1;
                Some(std::f64::consts::PI)
            }
            c if c.is_ascii_alphabetic() => {
                let start = self.at;
                while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.at += 1;
                }
                let name: String = self.chars[start..self.at].iter().collect();
                match name.to_ascii_lowercase().as_str() {
                    "pi" => Some(std::f64::consts::PI),
                    "sqrt" => {
                        self.space();
                        (self.peek()? == '(').then_some(())?;
                        self.operations += 1;
                        Some(self.value()?.sqrt())
                    }
                    _ => None,
                }
            }
            _ => self.number(),
        }
    }

    /// Digits with a decimal point (or comma), thousands apart by spaces ("12 500") or,
    /// where the comma is no decimal one, by commas.
    fn number(&mut self) -> Option<f64> {
        let mut text = String::new();
        let mut fraction = false;
        while let Some(c) = self.peek() {
            match c {
                '0'..='9' => text.push(c),
                '.' if !fraction => {
                    fraction = true;
                    text.push('.');
                }
                ',' if self.comma && !fraction => {
                    fraction = true;
                    text.push('.');
                }
                ',' | ' ' | '\u{a0}' | '\u{202f}'
                    if !fraction
                        && !text.is_empty()
                        && !(c == ',' && self.comma)
                        && self.thousands(self.at + 1) => {}
                _ => break,
            }
            self.at += 1;
        }
        text.chars().any(|c| c.is_ascii_digit()).then_some(())?;
        text.parse().ok()
    }

    /// Whether exactly three digits start at `at`.
    fn thousands(&self, at: usize) -> bool {
        let digit = |i: usize| self.chars.get(i).is_some_and(char::is_ascii_digit);
        digit(at) && digit(at + 1) && digit(at + 2) && !digit(at + 3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculations() {
        for (text, want) in [
            ("2+2", "4"),
            ("2 + 2 * 3", "8"),
            ("(2+2)*3", "12"),
            ("12x7", "84"),
            ("7 / 2", "3.5"),
            ("0.1+0.2", "0.3"),
            ("1/3", "0.33333333333"),
            ("10-2-3", "5"),
            ("2^10", "1024"),
            ("2**3^2", "512"),
            ("-3^2", "-9"),
            ("2^-1", "0.5"),
            ("2*-3", "-6"),
            ("100+23%", "123"),
            ("200-10%", "180"),
            ("50*20%", "10"),
            ("sqrt(16)+1", "5"),
            ("√9", "3"),
            ("2*pi", "6.28318530718"),
            ("12 500 * 2", "25000"),
            ("1,000,000/4", "250000"),
            ("2+2=", "4"),
            ("=5", "5"),
            ("1-1", "0"),
            ("0*-1", "0"),
            ("2^100", "1.26765060023e30"),
            ("999999999999*3", "2999999999997"),
        ] {
            assert_eq!(result(text, false).as_deref(), Some(want), "{text}");
        }
        assert_eq!(result("1,5*3", true).as_deref(), Some("4,5"));
        assert_eq!(result("1.5*3", true).as_deref(), Some("4,5"));
    }

    #[test]
    fn not_calculations() {
        for text in [
            "", "=", "7", "-7", "7zip", "7-zip", "firefox", "c++", "x", "2+", "(2+3", "2+3)", "1/0", "0/0",
            "sqrt(-1)", "sqrt", "pi", "2 3+1", "1..2+1", "gtk+", "20%", "..+1",
        ] {
            assert_eq!(result(text, false), None, "{text}");
        }
        // Deep nesting ends in no result, not in a crash.
        assert_eq!(result(&"(".repeat(100_000), false), None);
        assert_eq!(result(&format!("{}1+1", "-".repeat(100_000)), false), None);
    }
}
