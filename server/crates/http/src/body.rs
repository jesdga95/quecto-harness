//! A request body read by Go's rules: keys match whatever their case and the
//! last one wins, unknown keys are ignored, null leaves a plain value alone,
//! and the first value of the wrong type is reported.

use serde::de::{Deserialize, IgnoredAny, MapAccess, Visitor};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// The first value of the wrong type.
pub struct Mismatch {
    value: String,
    field: String,
    owner: &'static str,
    go_type: &'static str,
}

impl Mismatch {
    fn message(&self) -> String {
        let Mismatch {
            value,
            field,
            owner,
            go_type,
        } = self;
        if field.is_empty() {
            format!("json: cannot unmarshal {value} into Go value of type {go_type}")
        } else {
            format!(
                "json: cannot unmarshal {value} into Go struct field {owner}.{field} of type {go_type}"
            )
        }
    }
}

#[derive(Default)]
pub struct Reading {
    path: Vec<&'static str>,
    owner: &'static str,
    failure: Option<Mismatch>,
}

impl Reading {
    fn wrong(&mut self, raw: &str, go_type: &'static str) {
        if self.failure.is_some() {
            return;
        }
        let value = match raw.as_bytes().first() {
            Some(b'"') => "string".to_owned(),
            Some(b't' | b'f') => "bool".to_owned(),
            Some(b'[') => "array".to_owned(),
            Some(b'{') => "object".to_owned(),
            _ if go_type.starts_with("int") => format!("number {raw}"),
            _ => "number".to_owned(),
        };
        self.failure = Some(Mismatch {
            value,
            field: self.path.join("."),
            owner: self.owner,
            go_type,
        });
    }
}

/// A value read from a body into the place it has.
pub trait Read {
    fn read(&mut self, raw: &str, r: &mut Reading);
}

macro_rules! scalar {
    ($t:ty, $go:literal) => {
        impl Read for $t {
            fn read(&mut self, raw: &str, r: &mut Reading) {
                if raw == "null" {
                    return;
                }
                match gostd::from_str::<$t>(raw) {
                    Ok(v) => *self = v,
                    Err(_) => r.wrong(raw, $go),
                }
            }
        }
    };
}

scalar!(bool, "bool");
scalar!(i64, "int");
scalar!(f64, "float64");
scalar!(String, "string");

/// Null is None.
impl<T: Read + Default> Read for Option<T> {
    fn read(&mut self, raw: &str, r: &mut Reading) {
        if raw == "null" {
            *self = None;
        } else {
            self.get_or_insert_with(T::default).read(raw, r);
        }
    }
}

/// A field that tells a value left out from one sent as null.
#[derive(Default)]
pub struct Patch<T> {
    pub set: bool,
    pub value: Option<T>,
}

impl<T: Read + Default> Read for Patch<T> {
    fn read(&mut self, raw: &str, r: &mut Reading) {
        self.set = true;
        self.value.read(raw, r);
    }
}

impl<T: Read + Default> Read for Vec<T> {
    fn read(&mut self, raw: &str, r: &mut Reading) {
        if raw == "null" {
            self.clear();
            return;
        }
        let Ok(items) = serde_json::from_str::<Vec<&RawValue>>(raw) else {
            return r.wrong(raw, "[]interface {}");
        };
        self.clear();
        for item in items {
            let mut value = T::default();
            value.read(item.get(), r);
            self.push(value);
        }
    }
}

/// The members of an object in the order written.
struct Members<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Members<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> Visitor<'de> for V<'a> {
            type Value = Members<'a>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members<'a>, A::Error> {
                let mut out = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    out.push((key, map.next_value()?));
                }
                Ok(Members(out))
            }
        }
        d.deserialize_map(V(std::marker::PhantomData))
    }
}

impl Read for BTreeMap<String, String> {
    fn read(&mut self, raw: &str, r: &mut Reading) {
        if raw == "null" {
            self.clear();
            return;
        }
        let Ok(members) = serde_json::from_str::<Members>(raw) else {
            return r.wrong(raw, "map[string]string");
        };
        for (key, value) in members.0 {
            let mut text = String::new();
            text.read(value.get(), r);
            self.insert(key, text);
        }
    }
}

/// Reads an object into a struct's fields. `each` reads the field at an index
/// of `names`.
pub fn object(
    raw: &str,
    r: &mut Reading,
    go_name: &'static str,
    go_type: &'static str,
    names: &[&'static str],
    mut each: impl FnMut(usize, &str, &mut Reading),
) {
    if raw == "null" {
        return;
    }
    let Ok(members) = serde_json::from_str::<Members>(raw) else {
        return r.wrong(raw, go_type);
    };
    for (key, value) in members.0 {
        if let Some(i) = gostd::decode::field_index(names, &key) {
            r.path.push(names[i]);
            let outer = std::mem::replace(&mut r.owner, go_name);
            each(i, value.get(), r);
            r.owner = outer;
            r.path.pop();
        }
    }
}

/// Structs read from a body: the name and type an error gives the struct, then
/// each field with its JSON name.
macro_rules! body {
    ($(
        struct $name:ident ($go_name:literal, $go_type:literal) {
            $($f:ident: $t:ty => $json:literal,)*
        }
    )*) => {$(
        #[derive(Default)]
        struct $name { $($f: $t,)* }

        impl $crate::body::Read for $name {
            fn read(&mut self, raw: &str, r: &mut $crate::body::Reading) {
                $crate::body::object(raw, r, $go_name, $go_type, &[$($json),*], |at, raw, r| {
                    let mut i = 0;
                    $(
                        if i == at {
                            return $crate::body::Read::read(&mut self.$f, raw, r);
                        }
                        i += 1;
                    )*
                    let _ = i;
                });
            }
        }
    )*};
}
pub(crate) use body;

/// The first JSON value of a body, which is all that is read. `whole` is false
/// when the body ran past its limit.
fn first(raw: &str, whole: bool) -> Result<&str, String> {
    let mut values = serde_json::Deserializer::from_str(raw).into_iter::<IgnoredAny>();
    let too_large = || "http: request body too large".to_owned();
    match values.next() {
        Some(Ok(_)) => {
            let end = values.byte_offset();
            // A number cut off at the limit still parses.
            if !whole && end == raw.len() {
                return Err(too_large());
            }
            Ok(raw[..end].trim_start())
        }
        Some(Err(e)) if !e.is_eof() => {
            let message = tools::args::read::<Nothing>(raw, false).1;
            Err(message.map_or_else(|| e.to_string(), |f| f.to_string()))
        }
        _ if !whole => Err(too_large()),
        None => Err("EOF".to_owned()),
        Some(Err(_)) => Err("unexpected EOF".to_owned()),
    }
}

#[derive(Default)]
struct Nothing;

impl tools::args::Arg for Nothing {
    fn read(&mut self, _: &mut tools::args::Reader) {}
}

/// Reads a body into a value, or says why it cannot be read.
/// The bracket that nests past the depth Go's reader allows.
fn too_deep(text: &str) -> Option<char> {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for c in text.chars() {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' if depth == 10000 => return Some(c),
            '{' | '[' => depth += 1,
            '}' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

pub fn decode<T: Read + Default>(raw: &[u8], whole: bool) -> Result<T, String> {
    let text = gostd::lossy(raw);
    if let Some(open) = too_deep(&text) {
        return Err(format!("invalid character '{open}' exceeded max depth"));
    }
    let value = first(&text, whole)?;
    let mut out = T::default();
    let mut r = Reading::default();
    out.read(value, &mut r);
    match r.failure {
        Some(f) => Err(f.message()),
        None => Ok(out),
    }
}
