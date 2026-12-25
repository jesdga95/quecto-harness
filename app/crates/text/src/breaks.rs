//! Where a line may break. Pairs of printable ASCII follow Chrome's own table,
//! and everything else follows Unicode line breaking.

use crate::ascii_breaks::ASCII_BREAKS;

fn printable(c: char) -> bool {
    ('!'..='~').contains(&c)
}

/// Byte offsets before which a line may start, in order. Mandatory breaks are
/// left to the caller, which keeps them out of `text`.
pub fn opportunities(text: &str) -> Vec<usize> {
    let mut uax = unicode_linebreak::linebreaks(text)
        .map(|(at, _)| at)
        .peekable();
    let mut out = Vec::new();
    let (mut before, mut previous) = (' ', None::<char>);
    for (at, c) in text.char_indices() {
        let mut unicode = false;
        while uax.peek().is_some_and(|&u| u <= at) {
            unicode |= uax.next() == Some(at);
        }
        if let Some(p) = previous {
            // A browser starts a line after any space, whatever follows it.
            let allowed = if p == ' ' && c != ' ' {
                true
            } else if printable(p) && printable(c) {
                let pair = ASCII_BREAKS[p as usize - 33] >> (c as u32 - 33) & 1 == 1;
                pair && !(p == '-' && c.is_ascii_digit() && !before.is_ascii_alphanumeric())
            } else {
                unicode
            };
            if allowed {
                out.push(at);
            }
            before = p;
        }
        previous = Some(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn follows_chrome() {
        let at = |s: &str| super::opportunities(s);
        assert_eq!(at("a b"), [2]);
        assert_eq!(at("a ..b"), [2]);
        assert_eq!(at("src/a.go"), Vec::<usize>::new());
        assert_eq!(at("well-known"), [5]);
        assert_eq!(at("a?b"), [2]);
        assert_eq!(at("中文"), [3]);
    }
}
