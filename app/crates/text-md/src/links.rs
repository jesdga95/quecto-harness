//! Which addresses may be followed, and which words name a file.

use client::js;

/// Keeps http, https, mailto and relative addresses. Everything else,
/// `javascript:` and `data:` included, is refused.
pub fn safe_url(raw: &str) -> Option<String> {
    let url: String = raw
        .chars()
        .filter(|&c| c > '\u{20}' && c != '\u{7f}')
        .collect();
    if url.is_empty() || url.starts_with("//") {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    if ["http:", "https:", "mailto:"]
        .iter()
        .any(|s| lower.starts_with(s))
    {
        return Some(url);
    }
    if has_scheme(&url) {
        return None;
    }
    Some(url)
}

pub(crate) fn has_scheme(url: &str) -> bool {
    let Some((head, _)) = url.split_once(':') else {
        return false;
    };
    head.starts_with(|c: char| c.is_ascii_alphabetic())
        && head
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

pub const IMAGE: &str = "svg png jpg jpeg gif webp avif ico bmp";
pub const TEXT: &str = "md markdown mdx txt rst log csv tsv adoc";
pub const CODE: &str = "py go ts tsx js jsx mjs cjs rs c h cc cpp hpp cs java kt kts swift rb php lua \
sh bash zsh fish ps1 sql html htm css scss sass less svelte vue astro json jsonc jsonl yaml yml \
toml ini cfg conf xml env mod sum lock gradle mk tf hcl proto graphql gql r jl dart ex exs erl hs \
ml scala clj zig nim pl ipynb dockerfile nix wgsl glsl";
pub const BARE: &str = "Makefile Dockerfile LICENSE README Gemfile Rakefile Procfile Justfile";

fn listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|w| w == word)
}

fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// A file a piece of inline code or a link names, and the line it asks for,
/// 0 when it names none.
#[derive(Clone, Debug, PartialEq)]
pub struct FileRef {
    pub path: String,
    pub line: u64,
}

/// `decodeURI`, which leaves the reserved characters encoded.
fn decode_uri(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))?;
            let v = u8::from_str_radix(hex, 16).ok()?;
            if b";/?:@&=+$,#".contains(&v) {
                out.extend_from_slice(&b[i..i + 3]);
            } else {
                out.push(v);
            }
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn strip_number(text: &str) -> Option<(&str, &str)> {
    let digits = text.len() - text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let head = text[..text.len() - digits].strip_suffix(':')?;
    Some((head, &text[text.len() - digits..]))
}

/// Splits a `:line` or `:line:col` suffix off a path.
fn split_line(text: &str) -> (&str, u64) {
    let Some((head, last)) = strip_number(text) else {
        return (text, 0);
    };
    let (head, line) = strip_number(head).unwrap_or((head, last));
    (
        head,
        line.parse().ok().filter(|&n| n < 1 << 53).unwrap_or(0),
    )
}

pub fn file_target(raw: &str) -> Option<FileRef> {
    let mut text = js::trim(raw).to_string();
    if let Some(rest) = text.strip_prefix("file://") {
        text = decode_uri(rest)?;
    }
    if text.is_empty()
        || text.encode_utf16().count() > 300
        || text.chars().any(js::is_space)
        || text.contains("://")
        || text.starts_with('-')
        || text.starts_with('~')
    {
        return None;
    }
    let (path, line) = split_line(&text);
    if path.ends_with('/') {
        return None;
    }
    let mut segments = path.strip_prefix("./").unwrap_or(path).split('/');
    let plain = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.@+-".contains(c))
    };
    let mut name = "";
    if !segments.all(|s| {
        name = s;
        plain(s)
    }) {
        return None;
    }
    let ext = extension(name);
    let known =
        listed(BARE, name) || listed(IMAGE, &ext) || listed(TEXT, &ext) || listed(CODE, &ext);
    known.then(|| FileRef {
        path: path.to_string(),
        line,
    })
}
