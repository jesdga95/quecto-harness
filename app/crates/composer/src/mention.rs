//! An `@` before the caret, and the word after it, is a file being named.

use std::ops::Range;

/// The mention the text before the caret ends in: the byte offset of its `@`
/// and the word typed after it. `before` may start partway through the text,
/// in which case `whole` is false.
pub(crate) fn at_caret(before: &str, whole: bool) -> Option<(usize, &str)> {
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().any(char::is_whitespace) {
        return None;
    }
    match before[..at].chars().next_back() {
        Some(c) if c.is_whitespace() => Some((at, query)),
        None if whole => Some((at, query)),
        _ => None,
    }
}

/// The range a chosen path replaces, and what replaces it.
pub(crate) fn insertion(at: usize, query: &str, path: &str) -> (Range<usize>, String) {
    (at..at + 1 + query.len(), format!("@{path} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_at_counts_at_the_start_or_after_a_space() {
        assert_eq!(at_caret("@hub", true), Some((0, "hub")));
        assert_eq!(at_caret("see @", true), Some((4, "")));
        assert_eq!(at_caret("see\n@a/b.go", true), Some((4, "a/b.go")));
        assert_eq!(at_caret("me@host", true), None);
        assert_eq!(at_caret("@one two", true), None);
        assert_eq!(at_caret("@@", true), None);
        assert_eq!(at_caret("@tail", false), None);
        assert_eq!(insertion(4, "hu", "a.go"), (4..7, "@a.go ".to_owned()));
    }
}
