//! Text a person typed: kept as written, with the files quoted by `@` as links.

use client::js;

use crate::links::file_target;
use crate::parse::basename;
use crate::{Block, Inline, Options, Style};

const CLOSING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"'];

/// One block holding `source`. An `@` counts only at the start or after white
/// space, so an address is left alone, and closing punctuation stays outside.
pub fn plain(source: &str, options: Options) -> Vec<Block> {
    if source.is_empty() {
        return Vec::new();
    }
    let text = |s: &str| Inline::Text(s.to_string(), Style::default());
    let mut out = Vec::new();
    let mut done = 0;
    let mut before = true;
    for (at, c) in source.char_indices() {
        if c == '@' && before && options.files && at >= done {
            let rest = &source[at + 1..];
            let word = &rest[..rest.find(js::is_space).unwrap_or(rest.len())];
            let name = word.trim_end_matches(CLOSING);
            if let Some(file) = file_target(name) {
                if at > done {
                    out.push(text(&source[done..at]));
                }
                out.push(Inline::File {
                    file,
                    label: basename(name),
                    code: true,
                    style: Style::default(),
                });
                done = at + 1 + name.len();
            }
        }
        before = js::is_space(c);
    }
    if done < source.len() {
        out.push(text(&source[done..]));
    }
    vec![Block::Plain(out)]
}
