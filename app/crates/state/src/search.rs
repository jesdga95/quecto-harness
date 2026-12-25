//! The results of one search, read off its tool call.

use client::js::trim as js_trim;
use serde_json::{Map, Value};
use text_md::safe_url;

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub title: String,
    /// None when the address is not safe to link.
    pub url: Option<String>,
    pub host: String,
    /// The day the page carries, or empty.
    pub published: String,
    pub body: Vec<String>,
}

/// The site an address belongs to, without www. One with no authority has
/// none, and one too malformed to split is its own host.
pub fn host(address: &str) -> String {
    let url = js_trim(address);
    let Some((scheme, rest)) = url.split_once(':') else {
        return address.to_owned();
    };
    let letters = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(letters) {
        return address.to_owned();
    }
    let scheme = scheme.to_ascii_lowercase();
    let Some(rest) = rest.strip_prefix("//") else {
        return String::new();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let default = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        "ftp" => ":21",
        _ => "",
    };
    let authority = if default.is_empty() {
        authority
    } else {
        authority.strip_suffix(default).unwrap_or(authority)
    };
    let web = !default.is_empty();
    if authority.contains(char::is_whitespace) || (web && authority.is_empty()) {
        return address.to_owned();
    }
    let host = authority.to_lowercase();
    host.strip_prefix("www.").map(str::to_owned).unwrap_or(host)
}

fn is_cut(line: &str) -> bool {
    line.strip_prefix("... ")
        .and_then(|r| r.strip_suffix(" bytes omitted ..."))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_dropped_note(line: &str) -> bool {
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    digits > 0
        && ["result", "results"].iter().any(|r| {
            ["was", "were"]
                .iter()
                .any(|w| line[digits..] == format!(" further {r} had no address and {w} dropped."))
        })
}

fn passages(lines: &[&str]) -> Vec<String> {
    fn flush(held: &mut Vec<&str>, out: &mut Vec<String>) {
        let text = js_trim(&held.join("\n")).to_owned();
        if !text.is_empty() {
            out.push(text);
        }
        held.clear();
    }
    let start = usize::from(lines.first().is_some_and(|l| l.starts_with("published ")));
    let (mut out, mut held) = (Vec::new(), Vec::new());
    for line in lines.iter().skip(start) {
        let text = js_trim(line);
        if is_cut(text) || is_dropped_note(text) {
            break;
        }
        if text.is_empty() || text == "..." {
            flush(&mut held, &mut out);
        } else {
            held.push(*line);
        }
    }
    flush(&mut held, &mut out);
    out
}

/// Each result's address is on a line of its own, above its passages.
fn bodies(output: &str, addresses: &[String]) -> Vec<Vec<String>> {
    let lines: Vec<&str> = output.split('\n').collect();
    let mut from = 0;
    let at: Vec<Option<usize>> = addresses
        .iter()
        .map(|a| {
            if a.is_empty() {
                return None;
            }
            let line = lines.iter().skip(from).position(|l| l == a)? + from;
            from = line + 1;
            Some(line)
        })
        .collect();
    (0..addresses.len())
        .map(|i| {
            let Some(start) = at[i] else {
                return Vec::new();
            };
            // The next title sits above its address, with a blank above that.
            let end = at[i + 1..]
                .iter()
                .flatten()
                .next()
                .map_or(lines.len(), |n| n.saturating_sub(1));
            passages(lines.get(start + 1..end).unwrap_or_default())
        })
        .collect()
}

pub fn hits(meta: Option<&Map<String, Value>>, output: &str) -> Vec<SearchHit> {
    let Some(raw) = meta.and_then(|m| m.get("hits")).and_then(Value::as_array) else {
        return Vec::new();
    };
    let found: Vec<(String, String, String)> = raw
        .iter()
        .filter_map(Value::as_object)
        .map(|h| {
            let get = |k: &str| h.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            (get("title"), get("url"), get("published"))
        })
        .filter(|(title, address, _)| !address.is_empty() || !title.is_empty())
        .collect();
    let addresses: Vec<String> = found.iter().map(|f| f.1.clone()).collect();
    let mut passages = bodies(output, &addresses).into_iter();
    found
        .into_iter()
        .map(|(title, address, published)| SearchHit {
            title,
            url: safe_url(&address),
            host: if address.is_empty() {
                String::new()
            } else {
                host(&address)
            },
            published: published.chars().take(10).collect(),
            body: passages.next().unwrap_or_default(),
        })
        .collect()
}
