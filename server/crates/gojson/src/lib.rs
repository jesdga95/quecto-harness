//! JSON written byte for byte as Go's encoding/json writes it: HTML characters
//! and U+2028/9 escaped, floats in Go's notation, raw values compacted.
//! Struct fields keep declaration order; dynamic objects go through `Sorted`.

use serde::Serialize;
use serde::ser::{SerializeMap, SerializeSeq, Serializer};
use serde_json::Value;
use serde_json::ser::{CompactFormatter, Formatter};
use std::io::{self, Write};

/// Stands for one byte of text that was not UTF-8. It is written as the escape
/// Go writes for such a byte, and reads back as U+FFFD.
pub const BAD_BYTE: char = '\u{FDD0}';

/// A value whose objects are written in byte order of their keys, as Go writes maps.
pub struct Sorted<'a>(pub &'a Value);

impl Serialize for Sorted<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort_unstable();
                let mut map = s.serialize_map(Some(keys.len()))?;
                for k in keys {
                    map.serialize_entry(k, &Sorted(&o[k.as_str()]))?;
                }
                map.end()
            }
            Value::Array(a) => {
                let mut seq = s.serialize_seq(Some(a.len()))?;
                for v in a {
                    seq.serialize_element(&Sorted(v))?;
                }
                seq.end()
            }
            other => other.serialize(s),
        }
    }
}

pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out,
        Go(CompactFormatter),
    ))?;
    Ok(out)
}

pub fn to_string<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    to_vec(value).map(utf8)
}

/// Go's MarshalIndent with no prefix and two spaces: the compact bytes,
/// indented, so that raw values are laid out too.
pub fn to_string_pretty<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    to_vec(value).map(|compact| utf8(indent(&compact)))
}

fn indent(compact: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(compact.len() * 2);
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    let line = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        out.resize(out.len() + 2 * depth, b' ');
    };
    for (i, &c) in compact.iter().enumerate() {
        if in_string {
            in_string = escaped || c != b'"';
            escaped = !escaped && c == b'\\';
            out.push(c);
            continue;
        }
        match c {
            b'{' | b'[' => {
                out.push(c);
                depth += 1;
                if !matches!(compact.get(i + 1), Some(b'}' | b']')) {
                    line(&mut out, depth);
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if !matches!(out.last(), Some(b'{' | b'[')) {
                    line(&mut out, depth);
                }
                out.push(c);
            }
            b',' => {
                out.push(c);
                line(&mut out, depth);
            }
            b':' => out.extend_from_slice(b": "),
            _ => {
                in_string = c == b'"';
                out.push(c);
            }
        }
    }
    out
}

fn utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Writes text that needs no JSON escape, escaping what Go escapes on top.
fn html_safe<W: Write + ?Sized>(w: &mut W, text: &str) -> io::Result<()> {
    let mut from = 0;
    for (i, c) in text.char_indices() {
        let escape = match c {
            '<' => "\\u003c",
            '>' => "\\u003e",
            '&' => "\\u0026",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            BAD_BYTE => "\\ufffd",
            _ => continue,
        };
        w.write_all(&text.as_bytes()[from..i])?;
        w.write_all(escape.as_bytes())?;
        from = i + c.len_utf8();
    }
    w.write_all(&text.as_bytes()[from..])
}

/// A float as Go formats it in JSON.
pub fn float(v: f64) -> String {
    let abs = v.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let s = format!("{v:e}");
        match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        }
    } else {
        format!("{v}")
    }
}

/// Removes the space between the tokens of valid JSON, escaping as Go does.
fn compact<W: Write + ?Sized>(w: &mut W, raw: &str) -> io::Result<()> {
    let (mut in_string, mut escaped) = (false, false);
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else if matches!(c, ' ' | '\t' | '\n' | '\r') {
            continue;
        } else if c == '"' {
            in_string = true;
        }
        out.push(c);
    }
    html_safe(w, &out)
}

struct Go<F>(F);

macro_rules! forward {
    ($($name:ident($($arg:ident: $t:ty),*);)*) => {$(
        fn $name<W: Write + ?Sized>(&mut self, w: &mut W $(, $arg: $t)*) -> io::Result<()> {
            self.0.$name(w $(, $arg)*)
        }
    )*};
}

impl<F: Formatter> Formatter for Go<F> {
    forward! {
        begin_array();
        end_array();
        begin_array_value(first: bool);
        end_array_value();
        begin_object();
        end_object();
        begin_object_key(first: bool);
        begin_object_value();
        end_object_value();
    }

    fn write_string_fragment<W: Write + ?Sized>(&mut self, w: &mut W, s: &str) -> io::Result<()> {
        html_safe(w, s)
    }

    fn write_f64<W: Write + ?Sized>(&mut self, w: &mut W, v: f64) -> io::Result<()> {
        w.write_all(float(v).as_bytes())
    }

    fn write_f32<W: Write + ?Sized>(&mut self, w: &mut W, v: f32) -> io::Result<()> {
        // The shortest text of the f32 itself, which widening would lengthen.
        let v = format!("{v}").parse().unwrap_or(f64::from(v));
        self.write_f64(w, v)
    }

    fn write_raw_fragment<W: Write + ?Sized>(&mut self, w: &mut W, raw: &str) -> io::Result<()> {
        compact(w, raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::value::RawValue;

    #[test]
    fn writes_as_go_does() {
        let v: Value =
            serde_json::from_str(r#"{"b":"<a & b>\u2028\u0001\b\f\n","a":[1.0,0.8,1e-7,1e21,5]}"#)
                .unwrap();
        assert_eq!(
            to_string(&Sorted(&v)).unwrap(),
            r#"{"a":[1,0.8,1e-7,1e+21,5],"b":"\u003ca \u0026 b\u003e\u2028\u0001\b\f\n"}"#
        );
        let raw = RawValue::from_string("{ \"z\" : \"<\\\" >\",\n \"a\": [ ] }".into()).unwrap();
        assert_eq!(
            to_string(&raw).unwrap(),
            r#"{"z":"\u003c\" \u003e","a":[]}"#
        );
    }

    #[test]
    fn maps_stay_sorted() {
        let v: Value = serde_json::from_str(r#"{"z":1,"a":2}"#).unwrap();
        assert_eq!(serde_json::to_string(&v).unwrap(), r#"{"a":2,"z":1}"#);
    }
}
