//! Text rules shared by the parsers.

/// Bytes as text, with one replacement character for every invalid byte, so
/// the result has the same length in characters whatever the encoding was.
pub fn lossy(bytes: &[u8]) -> String {
    gostd::lossy(bytes).into_owned()
}

/// A decimal number with an optional sign.
pub fn number(bytes: &[u8]) -> Option<i64> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

pub fn count(s: &str) -> i64 {
    s.trim().parse().unwrap_or_default()
}
