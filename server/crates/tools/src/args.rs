//! A call's arguments, read by the rules of Go's encoding/json. A key matches
//! whatever its case and the last one wins, and reading goes on past a value of
//! the wrong type, so the first such value is the one reported.

use gostd::decode::field_index;

/// The kind of JSON value a field takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Text,
    List,
    Object,
    Integer,
    Number,
}

impl Kind {
    fn takes(self) -> &'static str {
        match self {
            Kind::Bool => "boolean true or false",
            Kind::Text => "string",
            Kind::List => "list",
            Kind::Object => "object",
            Kind::Integer => "integer",
            Kind::Number => "number",
        }
    }
}

/// Why arguments could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The text is not JSON.
    Syntax(String),
    /// A value of the wrong kind, at a dotted field path that is empty for the
    /// arguments as a whole. `value` is what was found.
    Kind {
        field: String,
        value: String,
        want: Kind,
        type_name: &'static str,
    },
    /// A key no field takes, reported only by a strict read.
    Unknown(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Syntax(message) => f.write_str(message),
            Failure::Kind {
                field,
                value,
                type_name,
                ..
            } if field.is_empty() => write!(
                f,
                "json: cannot unmarshal {value} into Go value of type {type_name}"
            ),
            Failure::Kind {
                field, value, want, ..
            } => {
                write!(f, "{field} got {value}, expected JSON {}", want.takes())
            }
            Failure::Unknown(key) => write!(f, "json: unknown field {}", gostd::quote(key)),
        }
    }
}

/// A value read from arguments into the place it already has.
pub trait Arg {
    fn read(&mut self, r: &mut Reader);
}

/// Reads arguments whole. Unknown fields are ignored, since a small model
/// routinely invents one and the call should still run. A field of the wrong
/// kind is reported by name, and the call is not run.
pub fn decode<T: Arg + Default>(tool: &str, raw: &str) -> Result<T, String> {
    if raw.trim().is_empty() {
        return Err(format!("{tool}: the arguments were empty"));
    }
    match read(raw, false) {
        (value, None) => Ok(value),
        (_, Some(e)) => Err(match field_error(raw, &e) {
            Some(message) => format!("{tool}: {message}"),
            None => format!("{tool}: the arguments are not valid JSON: {e}"),
        }),
    }
}

/// Reads what it can, with the first failure beside it. A strict read reports
/// a key no field takes.
pub fn read<T: Arg + Default>(raw: &str, strict: bool) -> (T, Option<Failure>) {
    let mut out = T::default();
    if let Err(e) = gostd::syntax::check(raw.as_bytes()) {
        return (out, Some(Failure::Syntax(e)));
    }
    let mut r = Reader {
        raw,
        at: 0,
        path: Vec::new(),
        strict,
        failure: None,
    };
    r.space();
    out.read(&mut r);
    (out, r.failure)
}

/// A failure at one field, with the text the call put there and the kind the
/// field takes. None for every other failure.
pub fn field_error(raw: &str, failure: &Failure) -> Option<String> {
    let Failure::Kind {
        field, value, want, ..
    } = failure
    else {
        return None;
    };
    if field.is_empty() {
        return None;
    }
    let got = match value.as_str() {
        "bool" => "boolean",
        "array" => "list",
        other => other,
    };
    let path: Vec<&str> = field.split('.').collect();
    let text = raw_at(raw, &path, got);
    let got = if text.is_empty() {
        let article = if got.starts_with(['a', 'e', 'i', 'o', 'u']) {
            "an"
        } else {
            "a"
        };
        format!("{article} {got}")
    } else {
        format!("{got} {text}")
    };
    Some(format!("{field} got {got}, expected JSON {}", want.takes()))
}

/// The text a call put at a field path. The path carries no list positions, so
/// in a list the first element holding a value of the failed kind is shown.
fn raw_at(raw: &str, path: &[&str], kind: &str) -> String {
    let Some((head, rest)) = path.split_first() else {
        let text = raw.trim();
        return match text.char_indices().nth(80) {
            Some((end, _)) => format!("{}...", &text[..end]),
            None => text.to_owned(),
        };
    };
    if let Some(fields) = object(raw) {
        let value = fields.iter().rev().find(|(key, _)| key == head);
        return value.map_or(String::new(), |(_, v)| raw_at(v, rest, kind));
    }
    let mut first = String::new();
    for item in list(raw).unwrap_or_default() {
        let got = raw_at(item, path, kind);
        if looks_like(&got, kind) {
            return got;
        }
        if first.is_empty() {
            first = got;
        }
    }
    first
}

fn looks_like(text: &str, kind: &str) -> bool {
    match kind {
        "string" => text.starts_with('"'),
        "number" => text.starts_with(|c: char| c == '-' || c.is_ascii_digit()),
        "boolean" => text == "true" || text == "false",
        "object" => text.starts_with('{'),
        "list" => text.starts_with('['),
        _ => false,
    }
}

/// The members of a JSON object in the order written, each value as its text.
/// None when the text is not an object.
pub(crate) fn object(raw: &str) -> Option<Vec<(String, &str)>> {
    let mut r = Reader::over(raw)?;
    let mut out = Vec::new();
    if r.peek() != b'{' {
        return None;
    }
    r.members(|r, key| out.push((key, r.skip())));
    Some(out)
}

fn list(raw: &str) -> Option<Vec<&str>> {
    let mut r = Reader::over(raw)?;
    let mut out = Vec::new();
    if r.peek() != b'[' {
        return None;
    }
    r.elements(|r| out.push(r.skip()));
    Some(out)
}

/// A position in text already checked to be one JSON value.
pub struct Reader<'a> {
    raw: &'a str,
    at: usize,
    path: Vec<&'static str>,
    strict: bool,
    failure: Option<Failure>,
}

impl<'a> Reader<'a> {
    fn over(raw: &'a str) -> Option<Self> {
        gostd::syntax::check(raw.as_bytes()).ok()?;
        let mut r = Reader {
            raw,
            at: 0,
            path: Vec::new(),
            strict: false,
            failure: None,
        };
        r.space();
        Some(r)
    }

    fn peek(&self) -> u8 {
        self.raw.as_bytes().get(self.at).copied().unwrap_or(0)
    }

    fn space(&mut self) {
        while gostd::syntax::is_space(self.peek()) {
            self.at += 1;
        }
    }

    fn fail(&mut self, failure: Failure) {
        self.failure.get_or_insert(failure);
    }

    /// Passes over the next value and returns its text.
    fn skip(&mut self) -> &'a str {
        let bytes = self.raw.as_bytes();
        let from = self.at;
        let mut depth = 0;
        loop {
            match self.peek() {
                b'"' => {
                    self.at += 1;
                    while self.peek() != b'"' && self.at < bytes.len() {
                        self.at += if self.peek() == b'\\' { 2 } else { 1 };
                    }
                    self.at += 1;
                }
                b'{' | b'[' => {
                    depth += 1;
                    self.at += 1;
                }
                b'}' | b']' => {
                    depth -= 1;
                    self.at += 1;
                }
                b',' | b':' => self.at += 1,
                b if gostd::syntax::is_space(b) => self.at += 1,
                _ => {
                    while self.at < bytes.len()
                        && !matches!(self.peek(), b',' | b':' | b']' | b'}')
                        && !gostd::syntax::is_space(self.peek())
                    {
                        self.at += 1;
                    }
                }
            }
            if depth == 0 || self.at >= bytes.len() {
                return &self.raw[from..self.at.min(bytes.len())];
            }
        }
    }

    /// Reads a list, leaving the reader at each element in turn.
    fn elements(&mut self, mut each: impl FnMut(&mut Self)) {
        self.at += 1;
        self.space();
        while self.peek() != b']' && self.at < self.raw.len() {
            each(self);
            self.separator();
        }
        self.at += 1;
    }

    /// Reads an object, leaving the reader at each value in turn.
    fn members(&mut self, mut each: impl FnMut(&mut Self, String)) {
        self.at += 1;
        self.space();
        while self.peek() != b'}' && self.at < self.raw.len() {
            let key = unquote(self.skip());
            self.space();
            self.at += 1;
            self.space();
            each(self, key);
            self.separator();
        }
        self.at += 1;
    }

    fn separator(&mut self) {
        self.space();
        if self.peek() == b',' {
            self.at += 1;
            self.space();
        }
    }

    /// Records that the next value is not of the kind wanted, and passes it.
    fn mismatch(&mut self, want: Kind, type_name: &'static str) {
        let found = match self.peek() {
            b'"' => "string",
            b't' | b'f' => "bool",
            b'[' => "array",
            b'{' => "object",
            _ => "number",
        };
        self.wrong(found.to_owned(), want, type_name);
        self.skip();
    }

    fn wrong(&mut self, value: String, want: Kind, type_name: &'static str) {
        let field = self.path.join(".");
        self.fail(Failure::Kind {
            field,
            value,
            want,
            type_name,
        });
    }

    /// Reads an object into a struct's fields. `each` reads the field at an
    /// index of `names`.
    pub fn fields(
        &mut self,
        type_name: &'static str,
        names: &[&'static str],
        mut each: impl FnMut(&mut Self, usize),
    ) {
        match self.peek() {
            b'n' => {
                self.skip();
            }
            b'{' => self.members(|r, key| match field_index(names, &key) {
                Some(i) => {
                    r.path.push(names[i]);
                    each(r, i);
                    r.path.pop();
                }
                None => {
                    if r.strict {
                        r.fail(Failure::Unknown(key));
                    }
                    r.skip();
                }
            }),
            _ => self.mismatch(Kind::Object, type_name),
        }
    }
}

impl Arg for String {
    fn read(&mut self, r: &mut Reader) {
        match r.peek() {
            b'"' => *self = unquote(r.skip()),
            b'n' => {
                r.skip();
            }
            _ => r.mismatch(Kind::Text, "string"),
        }
    }
}

impl Arg for bool {
    fn read(&mut self, r: &mut Reader) {
        match r.peek() {
            b't' | b'f' => *self = r.skip() == "true",
            b'n' => {
                r.skip();
            }
            _ => r.mismatch(Kind::Bool, "bool"),
        }
    }
}

impl Arg for i64 {
    fn read(&mut self, r: &mut Reader) {
        match r.peek() {
            b'-' | b'0'..=b'9' => {
                let text = r.skip();
                match text.parse() {
                    Ok(n) => *self = n,
                    Err(_) => r.wrong(format!("number {text}"), Kind::Integer, "int"),
                }
            }
            b'n' => {
                r.skip();
            }
            _ => r.mismatch(Kind::Integer, "int"),
        }
    }
}

/// Null is None. Anything else leaves a value, a wrong one its default.
impl<T: Arg + Default> Arg for Option<T> {
    fn read(&mut self, r: &mut Reader) {
        if r.peek() == b'n' {
            r.skip();
            *self = None;
        } else {
            self.get_or_insert_with(T::default).read(r);
        }
    }
}

impl<T: Arg + Default> Arg for Vec<T> {
    fn read(&mut self, r: &mut Reader) {
        match r.peek() {
            b'n' => {
                r.skip();
                self.clear();
            }
            b'[' => {
                let mut n = 0;
                r.elements(|r| {
                    if n == self.len() {
                        self.push(T::default());
                    }
                    self[n].read(r);
                    n += 1;
                });
                self.truncate(n);
            }
            _ => r.mismatch(Kind::List, "[]"),
        }
    }
}

/// Structs read from a call's arguments: the name an error gives the struct,
/// then each field with its JSON name.
#[macro_export]
macro_rules! args {
    ($(
        $(#[$m:meta])*
        pub struct $name:ident ($go:literal) {
            $($(#[$fm:meta])* pub $f:ident: $t:ty => $json:literal,)*
        }
    )*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }

        impl $crate::args::Arg for $name {
            fn read(&mut self, r: &mut $crate::args::Reader) {
                r.fields($go, &[$($json),*], |r, at| {
                    let mut i = 0;
                    $(
                        if i == at {
                            return $crate::args::Arg::read(&mut self.$f, r);
                        }
                        i += 1;
                    )*
                    let _ = i;
                });
            }
        }
    )*};
}

/// The text of a JSON string. Half of a surrogate pair becomes U+FFFD.
fn unquote(quoted: &str) -> String {
    let inner = quoted
        .get(1..quoted.len().saturating_sub(1))
        .unwrap_or_default();
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let escape = rest.as_bytes().get(i + 1).copied().unwrap_or(b'\\');
        rest = rest.get(i + 2..).unwrap_or_default();
        match escape {
            b'b' => out.push('\x08'),
            b'f' => out.push('\x0c'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let unit = hex4(rest).unwrap_or(0xfffd);
                rest = rest.get(4..).unwrap_or_default();
                let low = rest.strip_prefix("\\u").and_then(hex4);
                match (unit, low) {
                    (0xd800..=0xdbff, Some(low @ 0xdc00..=0xdfff)) => {
                        let c = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                        out.push(char::from_u32(c).unwrap_or('\u{fffd}'));
                        rest = &rest[6..];
                    }
                    _ => out.push(char::from_u32(unit).unwrap_or('\u{fffd}')),
                }
            }
            other => out.push(char::from(other)),
        }
    }
    out.push_str(rest);
    out
}

fn hex4(s: &str) -> Option<u32> {
    let digits = s
        .get(..4)
        .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(digits, 16).ok()
}
