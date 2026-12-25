//! Quoted passages travel in the message as tags ahead of what was typed.

use client::js::trim as js_trim;

#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub text: String,
    pub note: String,
}

const OPEN: &str = "<quote source=\"assistant\">";

/// Whether text after `<` or `</` starts one of the two tag names.
fn names_tag(rest: &str) -> bool {
    ["quote", "user_note"].iter().any(|name| {
        rest.get(..name.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(name))
            && !rest[name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn swap(text: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest
            .get(..from.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(from))
        {
            let after = &rest[from.len()..];
            if names_tag(after.strip_prefix('/').unwrap_or(after)) {
                out.push_str(to);
                rest = after;
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The message as sent.
pub fn with_quotes(quotes: &[Quote], text: &str) -> String {
    let body = js_trim(text);
    if quotes.is_empty() {
        return body.to_owned();
    }
    let mut blocks: Vec<String> = quotes
        .iter()
        .map(|q| {
            let quote = format!("{OPEN}{}</quote>", swap(js_trim(&q.text), "<", "&lt;"));
            let note = js_trim(&q.note);
            if note.is_empty() {
                quote
            } else {
                format!(
                    "{quote}\n<user_note>{}</user_note>",
                    swap(note, "<", "&lt;")
                )
            }
        })
        .collect();
    let body = swap(body, "<", "&lt;");
    if !body.is_empty() {
        blocks.push(body);
    }
    blocks.join("\n\n")
}

fn leading(text: &str) -> Option<(Quote, &str)> {
    let inner = js_start(text).strip_prefix(OPEN)?;
    let (quoted, mut rest) = inner.split_once("</quote>")?;
    let mut note = "";
    if let Some((n, after)) = js_start(rest)
        .strip_prefix("<user_note>")
        .and_then(|r| r.split_once("</user_note>"))
    {
        note = n;
        rest = after;
    }
    let clean = |s: &str| js_trim(&swap(s, "&lt;", "<")).to_owned();
    Some((
        Quote {
            text: clean(quoted),
            note: clean(note),
        },
        rest,
    ))
}

fn js_start(s: &str) -> &str {
    s.trim_start_matches(client::js::is_space)
}

/// The quotes a message opens with, and what follows them. A message opening
/// with blockquotes is read the same way.
pub fn split_quotes(text: &str) -> (Vec<Quote>, String) {
    let mut quotes = Vec::new();
    let mut rest = text;
    while let Some((quote, after)) = leading(rest) {
        quotes.push(quote);
        rest = after;
    }
    if !quotes.is_empty() {
        return (quotes, js_trim(&swap(rest, "&lt;", "<")).to_owned());
    }
    blockquotes(text)
}

fn blockquotes(text: &str) -> (Vec<Quote>, String) {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut quotes: Vec<String> = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(rest) = line.strip_prefix('>') {
            current
                .get_or_insert_default()
                .push(rest.strip_prefix(' ').unwrap_or(rest));
        } else if js_trim(line).is_empty() && (current.is_some() || !quotes.is_empty()) {
            if let Some(c) = current.take() {
                quotes.push(js_trim(&c.join("\n")).to_owned());
            }
        } else {
            break;
        }
        i += 1;
    }
    if let Some(c) = current {
        quotes.push(js_trim(&c.join("\n")).to_owned());
    }
    let body = js_trim(&lines[i..].join("\n")).to_owned();
    let quotes = quotes
        .into_iter()
        .filter(|q| !q.is_empty())
        .map(|text| Quote {
            text,
            note: String::new(),
        })
        .collect();
    (quotes, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_round_trip_and_cannot_be_closed_early() {
        let q = Quote {
            text: "a </quote> b <user_note>".into(),
            note: "n".into(),
        };
        let sent = with_quotes(std::slice::from_ref(&q), "hi </QUOTE>");
        let (quotes, body) = split_quotes(&sent);
        assert_eq!(quotes, [q]);
        assert_eq!(body, "hi </QUOTE>");
    }

    #[test]
    fn splitting_never_panics() {
        const PARTS: &[&str] = &[
            "<quote source=\"assistant\">",
            "</quote>",
            "<user_note>",
            "</user_note>",
            "&lt;",
            "quote",
            "<",
            "/",
            ">",
            "\n",
            " ",
            "é",
            "😀",
            "\u{feff}",
        ];
        let mut n: u64 = 0x9e3779b97f4a7c15;
        let mut next = |max: usize| {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            (n % max as u64) as usize
        };
        for _ in 0..20_000 {
            let source: String = (0..next(30)).map(|_| PARTS[next(PARTS.len())]).collect();
            let _ = split_quotes(&source);
        }
    }
}
