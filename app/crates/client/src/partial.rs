//! Reads arguments out of a tool call's JSON while it is still arriving.

use crate::tools;
use serde_json::{Map, Value};

/// The arguments once they parse as a JSON object.
pub fn parse_args(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(raw) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// The keys whose string values a row draws while they arrive.
const DRAWN: [&str; 5] = ["path", "content", "command", "old_string", "new_string"];

/// A JSON string that may be cut off, decoded as its text arrives.
#[derive(Debug, Clone, Default)]
struct Text {
    text: String,
    /// The first half of a surrogate pair still waiting for the other.
    high: Option<u16>,
    done: bool,
}

impl Text {
    fn unit(&mut self, unit: u16) {
        if let Some(high) = self.high.take() {
            if (0xdc00..0xe000).contains(&unit) {
                let pair = char::decode_utf16([high, unit]).next();
                self.text.extend(pair.and_then(Result::ok));
                return;
            }
            self.text.push('\u{fffd}');
        }
        if (0xd800..0xdc00).contains(&unit) {
            self.high = Some(unit);
        } else {
            self.text
                .push(char::from_u32(unit.into()).unwrap_or('\u{fffd}'));
        }
    }

    fn push(&mut self, c: char) {
        for unit in c.encode_utf16(&mut [0; 2]) {
            self.unit(*unit);
        }
    }

    fn close(&mut self) {
        if self.high.take().is_some() {
            self.text.push('\u{fffd}');
        }
        self.done = true;
    }
}

#[derive(Debug, Clone, Default)]
enum State {
    /// Between strings.
    #[default]
    Outside,
    /// A key, or a value no row draws. `name` is empty once it is too long to matter.
    Plain { name: String, escaped: bool },
    /// The value at this index of `found`.
    Drawn { at: usize, escape: Escape },
}

#[derive(Debug, Clone, Default)]
enum Escape {
    #[default]
    None,
    Started,
    Hex(String),
}

/// What has been read of a call's arguments. Each fragment is read once.
#[derive(Debug, Clone, Default)]
pub struct Arguments {
    raw: String,
    state: State,
    /// The last string closed, while it can still turn out to be a key.
    last: Option<String>,
    /// The key whose value comes next.
    key: Option<usize>,
    found: Vec<(&'static str, Text)>,
    depth: i64,
    /// The whole object, once it has closed and parsed.
    whole: Option<Map<String, Value>>,
}

impl Arguments {
    pub fn push(&mut self, fragment: &str) {
        self.raw.push_str(fragment);
        let mut closed = false;
        for c in fragment.chars() {
            closed |= self.read(c);
        }
        let stale = self.whole.is_some() && !fragment.trim().is_empty();
        if closed || stale {
            self.whole = parse_args(&self.raw);
        }
    }

    /// Takes one character, saying whether it closed the outermost bracket.
    fn read(&mut self, c: char) -> bool {
        match &mut self.state {
            State::Outside => match c {
                '"' => {
                    self.last = None;
                    self.state = match self.key.take() {
                        Some(key) => {
                            self.found.push((DRAWN[key], Text::default()));
                            State::Drawn {
                                at: self.found.len() - 1,
                                escape: Escape::None,
                            }
                        }
                        None => State::Plain {
                            name: String::new(),
                            escaped: false,
                        },
                    };
                }
                ':' => {
                    let last = self.last.take();
                    self.key = last.and_then(|l| DRAWN.iter().position(|k| *k == l));
                }
                c if c.is_whitespace() => {}
                _ => {
                    self.last = None;
                    self.key = None;
                    match c {
                        '{' | '[' => self.depth += 1,
                        '}' | ']' => {
                            self.depth -= 1;
                            return self.depth == 0;
                        }
                        _ => {}
                    }
                }
            },
            State::Plain { name, escaped } => {
                if !*escaped && c == '"' {
                    self.last = Some(std::mem::take(name));
                    self.state = State::Outside;
                    return false;
                }
                *escaped = !*escaped && c == '\\';
                // Longer than any key in DRAWN can be no key at all.
                if name.len() <= 16 {
                    name.push(c);
                }
            }
            State::Drawn { at, escape } => {
                let value = &mut self.found[*at].1;
                match escape {
                    Escape::None => match c {
                        '"' => {
                            value.close();
                            self.state = State::Outside;
                        }
                        '\\' => *escape = Escape::Started,
                        c => value.push(c),
                    },
                    Escape::Started => {
                        *escape = Escape::None;
                        match c {
                            'u' => *escape = Escape::Hex(String::new()),
                            'n' => value.push('\n'),
                            't' => value.push('\t'),
                            'r' => value.push('\r'),
                            'b' => value.push('\u{8}'),
                            'f' => value.push('\u{c}'),
                            other => value.push(other),
                        }
                    }
                    Escape::Hex(hex) => {
                        hex.push(c);
                        if hex.chars().count() == 4 {
                            let digits: String =
                                hex.chars().take_while(char::is_ascii_hexdigit).collect();
                            value.unit(u16::from_str_radix(&digits, 16).unwrap_or(0));
                            *escape = Escape::None;
                        }
                    }
                }
            }
        }
        false
    }

    fn first(&self, key: &str) -> Option<&Text> {
        self.found.iter().find(|f| f.0 == key).map(|f| &f.1)
    }

    fn path(&self) -> Option<String> {
        self.first("path")
            .filter(|p| p.done)
            .map(|p| p.text.clone())
    }

    /// The arguments as they stand, and whether they are still partial. None
    /// while there is nothing to draw for this tool.
    pub fn read_as(&self, name: &str) -> Option<(Map<String, Value>, bool)> {
        if let Some(whole) = &self.whole {
            return Some((whole.clone(), false));
        }
        let mut args = Map::new();
        match name {
            tools::WRITE => {
                let content = self.first("content");
                let path = self.path();
                if path.is_none() && content.is_none() {
                    return None;
                }
                let content = content.map_or_else(String::new, |c| c.text.clone());
                args.insert("content".into(), content.into());
                if let Some(path) = path {
                    args.insert("path".into(), path.into());
                }
            }
            tools::EDIT => {
                let mut edits: Vec<Map<String, Value>> = Vec::new();
                for (key, value) in &self.found {
                    if !matches!(*key, "old_string" | "new_string") {
                        continue;
                    }
                    if *key == "old_string" || edits.is_empty() {
                        edits.push(Map::new());
                    }
                    if let Some(last) = edits.last_mut() {
                        last.insert((*key).into(), value.text.clone().into());
                    }
                }
                if edits.is_empty() {
                    return None;
                }
                let edits: Vec<Value> = edits.into_iter().map(Value::Object).collect();
                args.insert("edits".into(), edits.into());
                if let Some(path) = self.path() {
                    args.insert("path".into(), path.into());
                }
            }
            tools::BASH => {
                let command = self.first("command")?;
                args.insert("command".into(), command.text.clone().into());
            }
            _ => return None,
        }
        Some((args, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(name: &str, raw: &str) -> Option<(Map<String, Value>, bool)> {
        let mut args = Arguments::default();
        args.push(raw);
        args.read_as(name)
    }

    #[test]
    fn fragments_read_the_same_as_the_text_at_once() {
        let cases = [
            (
                "write",
                r#"{"path": "a\"b.txt", "content": "x\n\u00e9 \ud83d\ude00 \\ {\"path\": \"no\"} é"}"#,
            ),
            (
                "edit",
                r#"{"path":"a","edits":[{"old_string":"a}","new_string":"b"},{"new_string":"c"}]}"#,
            ),
            ("bash", r#"{ "command" : "echo \"hi\" \ud83d" }  "#),
            ("write", r#"{"content":"c","path":"p"}"#),
        ];
        for (name, raw) in cases {
            let mut args = Arguments::default();
            for (at, c) in raw.char_indices() {
                args.push(&raw[at..at + c.len_utf8()]);
                assert_eq!(
                    args.read_as(name),
                    whole(name, &raw[..at + c.len_utf8()]),
                    "{raw} at {at}"
                );
            }
        }
    }

    #[test]
    fn a_cut_value_is_drawn_as_far_as_it_got() {
        let got = whole("write", r#"{"path":"p","content":"a\ud83d"#).expect("drawn");
        assert_eq!(got.0["content"], "a");
        assert_eq!(got.0["path"], "p");
        assert!(got.1);
        assert_eq!(whole("write", r#"{"path":"p"#), None);
        let done = whole("write", r#"{"path":"p","content":"a"}"#).expect("parsed");
        assert!(!done.1);
    }
}
