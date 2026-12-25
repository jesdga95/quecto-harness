//! The macOS spell checker behind the input engine's spelling hook. AppKit is
//! called on the main thread only, which is where an input is drawn.

use std::ops::Range;

use gpui::{App, SharedString};
use gpui_base::input::SpellChecker;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{NSRange, NSString};

/// Text past this many bytes is left unchecked, to keep typing quick.
const LIMIT: usize = 20_000;

#[derive(Clone, Copy, Default)]
pub struct MacSpellChecker;

/// The byte offset of a UTF-16 offset in `text`.
fn byte_at(text: &str, utf16: usize) -> usize {
    let mut seen = 0;
    for (byte, c) in text.char_indices() {
        if seen >= utf16 {
            return byte;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// Paths, identifiers, links and file names are not prose.
fn looks_like_code(text: &str, range: &Range<usize>) -> bool {
    let start = text[..range.start]
        .rfind(char::is_whitespace)
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    let end = text[range.end..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| range.end + i);
    let token = text[start..end].trim_end_matches(['.', ',', ':', ';', '!', '?']);
    token.contains(['/', '\\', '_', '.', '@', '`', '='])
}

impl SpellChecker for MacSpellChecker {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        if text.is_empty() || text.len() > LIMIT {
            return Vec::new();
        }
        let checker = NSSpellChecker::sharedSpellChecker();
        let string = NSString::from_str(text);
        let total = string.length();
        let mut at = 0;
        let mut found = Vec::new();
        while at < total {
            let word: NSRange = checker.checkSpellingOfString_startingAt(&string, at as isize);
            // The checker wraps round to the start once it runs out.
            if word.length == 0 || word.location < at || word.location >= total {
                break;
            }
            let range = byte_at(text, word.location)..byte_at(text, word.location + word.length);
            if !looks_like_code(text, &range) {
                found.push(range);
            }
            at = word.location + word.length;
        }
        found
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        let checker = NSSpellChecker::sharedSpellChecker();
        let string = NSString::from_str(word);
        let range = NSRange::new(0, string.length());
        checker
            .guessesForWordRange_inString_language_inSpellDocumentWithTag(range, &string, None, 0)
            .map(|words| {
                words
                    .iter()
                    .take(5)
                    .map(|w| SharedString::from(w.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn learn(&self, word: &str, _: &mut App) {
        NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets_map_to_bytes() {
        let text = "a😀é b";
        assert_eq!(byte_at(text, 0), 0);
        assert_eq!(byte_at(text, 1), 1);
        assert_eq!(byte_at(text, 3), 5);
        assert_eq!(byte_at(text, 4), 7);
        assert_eq!(byte_at(text, 99), text.len());
    }

    #[test]
    fn code_is_not_prose() {
        let text = "see hub.go and wrold.";
        assert!(looks_like_code(text, &(4..7)));
        assert!(!looks_like_code(text, &(15..20)));
    }
}
