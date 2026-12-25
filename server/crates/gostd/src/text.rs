//! Text as Go formats and splits it.

/// Go's strconv.Quote.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if printable(c) => out.push(c),
            c if c < ' ' || c == '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if c < '\u{10000}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// The blocks of combining marks, which Go prints and Rust's escapes do not.
const MARKS: [(char, char); 14] = [
    ('\u{300}', '\u{36f}'),
    ('\u{483}', '\u{489}'),
    ('\u{591}', '\u{5c7}'),
    ('\u{610}', '\u{61a}'),
    ('\u{64b}', '\u{65f}'),
    ('\u{6d6}', '\u{6dc}'),
    ('\u{6df}', '\u{6ed}'),
    ('\u{900}', '\u{ebc}'),
    ('\u{f18}', '\u{fbc}'),
    ('\u{1ab0}', '\u{1ace}'),
    ('\u{1dc0}', '\u{1dff}'),
    ('\u{20d0}', '\u{20f0}'),
    ('\u{302a}', '\u{309a}'),
    ('\u{fe00}', '\u{fe2f}'),
];

fn printable(c: char) -> bool {
    match c {
        ' '..='~' => true,
        c if c.is_ascii() => false,
        c => {
            c.escape_debug().count() == 1
                || MARKS.iter().any(|(from, to)| (*from..=*to).contains(&c))
        }
    }
}

/// Go's strconv.FormatFloat with 'g' and the shortest precision.
pub fn float_g(v: f64) -> String {
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let e = format!("{v:e}");
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    } else {
        format!("{v}")
    }
}

/// Go's strings.TrimSpace.
pub fn trim(s: &str) -> &str {
    s.trim()
}

/// Go's strings.Fields joined by one space.
pub fn fields(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The longest prefix of at most n bytes that ends between characters.
pub fn cut(s: &str, n: usize) -> &str {
    &s[..s.floor_char_boundary(n)]
}

/// Go's strings.EqualFold, for the characters one lower-case character folds.
pub fn equal_fold(a: &str, b: &str) -> bool {
    let fold = |c: char| {
        let mut upper = c.to_uppercase();
        let c = match (upper.next(), upper.next()) {
            (Some(u), None) => u,
            _ => c,
        };
        let mut lower = c.to_lowercase();
        match (lower.next(), lower.next()) {
            (Some(l), None) => l,
            _ => c,
        }
    };
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// The bytes without the white space around them, which may hold broken UTF-8.
pub fn trim_bytes(mut bytes: &[u8]) -> &[u8] {
    let space = |b: &[u8]| {
        std::str::from_utf8(b).is_ok_and(|s| !s.is_empty() && s.chars().all(char::is_whitespace))
    };
    while let Some(n) = (1..=bytes.len().min(4)).find(|&n| space(&bytes[..n])) {
        bytes = &bytes[n..];
    }
    while let Some(n) = (1..=bytes.len().min(4)).find(|&n| space(&bytes[bytes.len() - n..])) {
        bytes = &bytes[..bytes.len() - n];
    }
    bytes
}

#[cfg(test)]
mod tests {
    #[test]
    fn space_is_trimmed_around_broken_text() {
        assert_eq!(
            super::trim_bytes(b" \xc2\xa0\xe2\x80\xa8a\xff \n"),
            b"a\xff"
        );
        assert_eq!(super::trim_bytes(b" \n"), b"");
    }

    use super::*;

    #[test]
    fn formats_as_go_does() {
        for (v, want) in [
            (0.96, "0.96"),
            (-1.0, "-1"),
            (123456.0, "123456"),
            (1234567.0, "1.234567e+06"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1e100, "1e+100"),
            (-0.0, "-0"),
        ] {
            assert_eq!(float_g(v), want);
        }
        assert_eq!(
            quote("a\"\\\n\x01\x7f\u{a0}\u{301}é日\u{200b}\u{e0001}"),
            r#""a\"\\\n\x01\x7f\u00a0\u0301é日\u200b\U000e0001""#.replace("\\u0301", "\u{301}")
        );
        assert!(equal_fold("ÉCLAIR", "éclair") && !equal_fold("a", "b"));
        assert_eq!(
            (cut("aé", 2), fields(" a \n\t b ")),
            ("a", "a b".to_owned())
        );
    }
}
