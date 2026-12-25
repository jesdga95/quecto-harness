//! What JavaScript does where Rust differs.

/// What `\s` matches, a byte order mark included.
pub fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `String.prototype.trim`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `Math.round`: halves go up.
pub fn round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}
