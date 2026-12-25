//! What more than one protocol uses to write requests and read replies.

use gostd::Raw;
use serde::Serialize;
use std::collections::BTreeMap;

/// A JSON object written in byte order of its keys, whatever order they are
/// set in. Each value is encoded as it is set.
#[derive(Default)]
pub struct Object(BTreeMap<&'static str, Vec<u8>>);

impl Object {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with<T: Serialize + ?Sized>(mut self, key: &'static str, value: &T) -> Self {
        self.set(key, value);
        self
    }

    pub fn set<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) {
        let encoded = gojson::to_vec(value).expect("plain values and raw JSON always encode");
        self.0.insert(key, encoded);
    }

    pub fn put(&mut self, key: &'static str, value: Vec<u8>) {
        self.0.insert(key, value);
    }

    /// Sets a number, refusing one JSON cannot hold.
    pub fn set_float(&mut self, key: &'static str, value: Option<f64>) -> Result<(), String> {
        let Some(v) = value else { return Ok(()) };
        if !v.is_finite() {
            let name = if v.is_nan() {
                "NaN"
            } else if v > 0.0 {
                "+Inf"
            } else {
                "-Inf"
            };
            return Err(format!("json: unsupported value: {name}"));
        }
        self.set(key, &v);
        Ok(())
    }

    pub fn into_bytes(self) -> Vec<u8> {
        let mut out = vec![b'{'];
        for (key, value) in self.0 {
            if out.len() > 1 {
                out.push(b',');
            }
            out.push(b'"');
            out.extend_from_slice(key.as_bytes());
            out.extend_from_slice(b"\":");
            out.extend_from_slice(&value);
        }
        out.push(b'}');
        out
    }
}

/// A JSON array of values already encoded.
pub fn array(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![b'['];
    out.extend_from_slice(&items.join(&b','));
    out.push(b']');
    out
}

/// One call gathered from pieces. Servers resend the id and name unevenly.
#[derive(Default, Clone)]
pub struct Partial {
    pub id: String,
    pub name: String,
    pub args: String,
}

/// Appends a piece, unless it repeats the whole of what is there. A piece of a
/// name often occurs in the part already gathered.
pub fn append_once(to: &mut String, piece: &str) {
    if to != piece {
        to.push_str(piece);
    }
}

/// The calls a reply made. One that never got a name counts as dropped, and
/// one with no id is named by its number.
pub fn finished_calls<'a>(
    calls: impl Iterator<Item = (i64, &'a Partial)>,
    dropped: &mut usize,
) -> Vec<crate::ToolCall> {
    let mut out = Vec::new();
    for (number, p) in calls {
        if p.name.is_empty() {
            *dropped += 1;
            continue;
        }
        let id = if p.id.is_empty() {
            format!("call_{number}")
        } else {
            p.id.clone()
        };
        out.push(crate::ToolCall::function(id, &p.name, &p.args));
    }
    out
}

gostd::go_struct! {
    pub struct Wrapper {
        pub error: BTreeMap<String, Raw> => "error",
    }
}

/// One string field of the error object in a response body, or empty.
pub fn error_field(body: &[u8], field: &str) -> String {
    let wrapper: Wrapper = gostd::from_slice(gostd::trim_bytes(body)).unwrap_or_default();
    let raw = wrapper.error.get(field).map_or("", Raw::get);
    gostd::from_str(raw).unwrap_or_default()
}

/// Text escaped for a query value, a space as a plus.
pub fn query_escape(text: &str) -> String {
    escape(text, b"-_.~", true)
}

/// Text escaped for one segment of a path.
pub fn path_escape(text: &str) -> String {
    escape(text, b"-_.~$&+=:@", false)
}

fn escape(text: &str, plain: &[u8], plus: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b' ' if plus => out.push('+'),
            b if b.is_ascii_alphanumeric() || plain.contains(&b) => out.push(char::from(b)),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_as_go_does() {
        assert_eq!(
            query_escape("Beta 30B/é~&=+"),
            "Beta+30B%2F%C3%A9~%26%3D%2B"
        );
        assert_eq!(
            path_escape("a b/c;,?$&+=:@é"),
            "a%20b%2Fc%3B%2C%3F$&+=:@%C3%A9"
        );
    }

    #[test]
    fn error_fields_read_only_text() {
        assert_eq!(
            error_field(br#" {"error":{"code":"x","type":4}} "#, "code"),
            "x"
        );
        assert_eq!(
            error_field(br#"{"error":{"code":"x","type":4}}"#, "type"),
            ""
        );
        assert_eq!(error_field(br#"{"error":"x"}"#, "code"), "");
        assert_eq!(error_field(b"nonsense", "code"), "");
    }
}
