//! JSON read as Go reads it: a key matches whatever its case and the last one
//! wins, an unknown key is ignored, null leaves a plain value as it was, and a
//! value of the wrong type is an error.

use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// A value that can be read into place, and that knows when omitempty drops it.
pub trait Field {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error>;
    fn is_empty(&self) -> bool {
        false
    }
}

/// Reads the next value into the place it holds.
pub struct Into<'a, T>(pub &'a mut T);

impl<'de, T: Field> DeserializeSeed<'de> for Into<'_, T> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        self.0.decode(d)
    }
}

/// Reads a whole document. Each byte that is not UTF-8 reads as one U+FFFD.
pub fn from_slice<T: Field + Default>(raw: &[u8]) -> serde_json::Result<T> {
    from_str(&lossy(raw))
}

/// Reads a whole document. An escaped half of a character reads as U+FFFD, and
/// a `Raw` value keeps the escape unless a string beside it had one as well.
pub fn from_str<T: Field + Default>(raw: &str) -> serde_json::Result<T> {
    read(raw).or_else(|e| match pair_surrogates(raw) {
        Some(paired) => read(&paired),
        None => Err(worded(raw, e)),
    })
}

/// A syntax error in Go's words.
fn worded(raw: &str, e: serde_json::Error) -> serde_json::Error {
    match crate::syntax::check(raw.as_bytes()) {
        Err(message) => serde::de::Error::custom(message),
        Ok(()) => e,
    }
}

fn read<T: Field + Default>(raw: &str) -> serde_json::Result<T> {
    let mut out = T::default();
    let mut d = serde_json::Deserializer::from_str(raw);
    out.decode(&mut d)?;
    d.end()?;
    Ok(out)
}

/// The text of bytes, with every byte that is not UTF-8 read as one U+FFFD.
pub fn lossy(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|_| '\u{FFFD}'));
    }
    Cow::Owned(out)
}

/// Replaces every escaped surrogate that has no other half. None when
/// there is none.
fn pair_surrogates(text: &str) -> Option<String> {
    if !text.contains("\\u") {
        return None;
    }
    let bytes = text.as_bytes();
    let unit = |at: usize| {
        let digits = bytes.get(at..at + 6)?.strip_prefix(b"\\u")?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut alone = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xD800..0xDC00) if matches!(unit(at + 6), Some(0xDC00..0xE000)) => at += 12,
            Some(0xD800..0xE000) => {
                alone.push(at);
                at += 6;
            }
            Some(_) => at += 6,
            None => at += 2,
        }
    }
    if alone.is_empty() {
        return None;
    }
    let mut out = text.to_owned();
    for at in alone {
        out.replace_range(at..at + 6, "\\ufffd");
    }
    Some(out)
}

/// A key as Go compares it when no field has it exactly.
fn fold(key: &str) -> impl Iterator<Item = char> + '_ {
    key.chars().map(|c| match c {
        '\u{212a}' => 'k',
        '\u{17f}' => 's',
        c => c.to_ascii_lowercase(),
    })
}

/// The index of the field a key names.
pub fn field_index(names: &[&str], key: &str) -> Option<usize> {
    names
        .iter()
        .position(|n| *n == key)
        .or_else(|| names.iter().position(|n| fold(n).eq(fold(key))))
}

macro_rules! scalar {
    ($t:ty, $what:literal, $empty:expr, { $($visit:tt)* }) => {
        impl Field for $t {
            fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
                struct V<'a>(&'a mut $t);
                impl<'de> Visitor<'de> for V<'_> {
                    type Value = ();
                    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                        f.write_str($what)
                    }
                    fn visit_unit<E: Error>(self) -> Result<(), E> {
                        Ok(())
                    }
                    $($visit)*
                }
                d.deserialize_any(V(self))
            }
            fn is_empty(&self) -> bool {
                let empty: fn(&$t) -> bool = $empty;
                empty(self)
            }
        }
    };
}

scalar!(bool, "true or false", |v| !*v, {
    fn visit_bool<E: Error>(self, v: bool) -> Result<(), E> {
        *self.0 = v;
        Ok(())
    }
});
scalar!(i64, "a whole number", |v| *v == 0, {
    fn visit_i64<E: Error>(self, v: i64) -> Result<(), E> {
        *self.0 = v;
        Ok(())
    }
    fn visit_u64<E: Error>(self, v: u64) -> Result<(), E> {
        *self.0 = i64::try_from(v).map_err(|_| E::custom("the number is too large"))?;
        Ok(())
    }
});
scalar!(f64, "a number", |v| *v == 0.0, {
    fn visit_f64<E: Error>(self, v: f64) -> Result<(), E> {
        *self.0 = v;
        Ok(())
    }
    fn visit_i64<E: Error>(self, v: i64) -> Result<(), E> {
        *self.0 = v as f64;
        Ok(())
    }
    fn visit_u64<E: Error>(self, v: u64) -> Result<(), E> {
        *self.0 = v as f64;
        Ok(())
    }
});
scalar!(String, "a string", |v| v.is_empty(), {
    fn visit_str<E: Error>(self, v: &str) -> Result<(), E> {
        v.clone_into(self.0);
        Ok(())
    }
    fn visit_string<E: Error>(self, v: String) -> Result<(), E> {
        *self.0 = v;
        Ok(())
    }
});

/// Null is None; anything else is read over the value already there.
impl<T: Field + Default> Field for Option<T> {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        struct V<'a, T>(&'a mut Option<T>);
        impl<'de, T: Field + Default> Visitor<'de> for V<'_, T> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a value or null")
            }
            fn visit_none<E: Error>(self) -> Result<(), E> {
                *self.0 = None;
                Ok(())
            }
            fn visit_unit<E: Error>(self) -> Result<(), E> {
                self.visit_none()
            }
            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
                self.0.get_or_insert_with(T::default).decode(d)
            }
        }
        d.deserialize_option(V(self))
    }
    fn is_empty(&self) -> bool {
        self.is_none()
    }
}

impl<T: Field + Default> Field for Vec<T> {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        struct V<'a, T>(&'a mut Vec<T>);
        impl<'de, T: Field + Default> Visitor<'de> for V<'_, T> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list")
            }
            fn visit_unit<E: Error>(self) -> Result<(), E> {
                self.0.clear();
                Ok(())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                self.0.clear();
                loop {
                    let mut item = T::default();
                    match seq.next_element_seed(Into(&mut item))? {
                        Some(()) => self.0.push(item),
                        None => return Ok(()),
                    }
                }
            }
        }
        d.deserialize_any(V(self))
    }
    fn is_empty(&self) -> bool {
        self.as_slice().is_empty()
    }
}

impl<T: Field + Default> Field for BTreeMap<String, T> {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        struct V<'a, T>(&'a mut BTreeMap<String, T>);
        impl<'de, T: Field + Default> Visitor<'de> for V<'_, T> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_unit<E: Error>(self) -> Result<(), E> {
                self.0.clear();
                Ok(())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                while let Some(key) = map.next_key::<String>()? {
                    let mut item = T::default();
                    map.next_value_seed(Into(&mut item))?;
                    self.0.insert(key, item);
                }
                Ok(())
            }
        }
        d.deserialize_any(V(self))
    }
    fn is_empty(&self) -> bool {
        BTreeMap::is_empty(self)
    }
}

/// Go holds every number of a dynamic value as a float64.
fn go_numbers(v: &mut Value) {
    const EXACT: u64 = 1 << 53;
    match v {
        Value::Number(n) => {
            let whole = n.as_u64().or_else(|| n.as_i64().map(i64::unsigned_abs));
            if whole.is_some_and(|w| w > EXACT) {
                *v = n.as_f64().map_or(Value::Null, Value::from);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(go_numbers),
        Value::Object(o) => o.values_mut().for_each(go_numbers),
        _ => {}
    }
}

impl Field for Value {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        *self = serde::Deserialize::deserialize(d)?;
        go_numbers(self);
        Ok(())
    }
    fn is_empty(&self) -> bool {
        self.is_null()
    }
}

/// JSON kept as it was written, or nothing. An explicit null is kept as null.
#[derive(Debug, Clone, Default)]
pub struct Raw(pub Option<Arc<RawValue>>);

impl Raw {
    /// The text, empty when there is none.
    pub fn get(&self) -> &str {
        self.0.as_deref().map_or("", RawValue::get)
    }
    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }
}

impl From<Box<RawValue>> for Raw {
    fn from(v: Box<RawValue>) -> Self {
        Raw(Some(v.into()))
    }
}

impl PartialEq for Raw {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl Serialize for Raw {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.as_deref().serialize(s)
    }
}

impl Field for Raw {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        *self = <Box<RawValue> as serde::Deserialize>::deserialize(d)?.into();
        Ok(())
    }
    fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

/// Makes a string type with `From<&str>` and `as_str` a field.
#[macro_export]
macro_rules! string_field {
    ($($t:ty),* $(,)?) => {$(
        impl $crate::Field for $t {
            fn decode<'de, D: $crate::__serde::Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
                let mut text: Option<String> = None;
                $crate::Field::decode(&mut text, d)?;
                if let Some(text) = text {
                    *self = <$t>::from(text.as_str());
                }
                Ok(())
            }
            fn is_empty(&self) -> bool {
                self.as_str().is_empty()
            }
        }
    )*};
}

string_field!(
    protocol::PermMode,
    protocol::Toolset,
    protocol::WorkMode,
    protocol::Effort
);

/// Skips a value no field takes.
pub fn skip<'de, A: MapAccess<'de>>(map: &mut A) -> Result<(), A::Error> {
    map.next_value::<IgnoredAny>().map(|_| ())
}

/// A struct with its JSON names, written in the order it is declared and read
/// by the rules of this module. `omitempty` after a name drops an empty value.
#[macro_export]
macro_rules! go_struct {
    ($(
        $(#[$m:meta])*
        pub struct $name:ident {
            $($(#[$fm:meta])* pub $f:ident: $t:ty => $json:literal $($omit:ident)?,)*
        }
    )*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }

        impl $crate::Field for $name {
            #[allow(unused_assignments)]
            fn decode<'de, D: $crate::__serde::Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
                const NAMES: &[&str] = &[$($json),*];
                struct V<'a>(&'a mut $name);
                impl<'de> $crate::__serde::de::Visitor<'de> for V<'_> {
                    type Value = ();
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str("an object")
                    }
                    fn visit_unit<E: $crate::__serde::de::Error>(self) -> Result<(), E> {
                        Ok(())
                    }
                    fn visit_map<A: $crate::__serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                        while let Some(key) = map.next_key::<String>()? {
                            let Some(at) = $crate::decode::field_index(NAMES, &key) else {
                                $crate::decode::skip(&mut map)?;
                                continue;
                            };
                            let mut i = 0;
                            $(
                                if i == at {
                                    map.next_value_seed($crate::decode::Into(&mut self.0.$f))?;
                                }
                                i += 1;
                            )*
                        }
                        Ok(())
                    }
                }
                d.deserialize_any(V(self))
            }
        }

        impl $crate::__serde::Serialize for $name {
            fn serialize<S: $crate::__serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                use $crate::__serde::ser::SerializeStruct;
                // The length only tells an empty object apart, and one field is enough for that.
                let mut out = s.serialize_struct(stringify!($name), 1)?;
                $(
                    if !$crate::go_struct!(@skip self.$f, $($omit)?) {
                        out.serialize_field($json, &self.$f)?;
                    }
                )*
                out.end()
            }
        }

        impl<'de> $crate::__serde::Deserialize<'de> for $name {
            fn deserialize<D: $crate::__serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let mut out = Self::default();
                $crate::Field::decode(&mut out, d)?;
                Ok(out)
            }
        }
    )*};
    (@skip $v:expr, omitempty) => { $crate::Field::is_empty(&$v) };
    (@skip $v:expr,) => { false };
}

#[cfg(test)]
mod tests {
    use super::*;

    go_struct! {
        pub struct Inner {
            pub a: Option<i64> => "a" omitempty,
            pub b: Option<Vec<String>> => "b",
        }
        pub struct Outer {
            pub skip_id: String => "skip_id",
            pub on: bool => "on" omitempty,
            pub inner: Option<Inner> => "inner" omitempty,
            pub meta: BTreeMap<String, Value> => "meta" omitempty,
            pub raw: Raw => "raw" omitempty,
            pub n: f64 => "n",
        }
    }

    fn round(text: &str) -> String {
        gojson::to_string(&from_str::<Outer>(text).unwrap()).unwrap()
    }

    #[test]
    fn reads_as_go_does() {
        for (text, want) in [
            ("{}", r#"{"skip_id":"","n":0}"#),
            ("null", r#"{"skip_id":"","n":0}"#),
            // Any case, the Kelvin sign and the long s match; an exact key is preferred.
            (r#"{"SKIP_ID":"a"}"#, r#"{"skip_id":"a","n":0}"#),
            (
                "{\"\u{17f}\u{212a}ip_id\":\"a\"}",
                r#"{"skip_id":"a","n":0}"#,
            ),
            // The last duplicate wins, null leaves a plain value, and an object is read over.
            (
                r#"{"skip_id":"a","skip_id":"b","SKIP_ID":null}"#,
                r#"{"skip_id":"b","n":0}"#,
            ),
            (
                r#"{"inner":{"a":0},"inner":{"b":[]}}"#,
                r#"{"skip_id":"","inner":{"a":0,"b":[]},"n":0}"#,
            ),
            (
                r#"{"inner":{"a":0},"inner":null}"#,
                r#"{"skip_id":"","n":0}"#,
            ),
            (
                r#"{"inner":{"b":null}}"#,
                r#"{"skip_id":"","inner":{"b":null},"n":0}"#,
            ),
            (
                r#"{"raw":null,"n":5.0}"#,
                r#"{"skip_id":"","raw":null,"n":5}"#,
            ),
            (
                r#"{"raw":{ "z":"\ud800", "a":1.50 }}"#,
                r#"{"skip_id":"","raw":{"z":"\ud800","a":1.50},"n":0}"#,
            ),
            (
                r#"{"meta":{"z":1,"a":9007199254740993}}"#,
                r#"{"skip_id":"","meta":{"a":9007199254740992,"z":1},"n":0}"#,
            ),
            (
                r#"{"x":[{"y":1}],"on":true}"#,
                r#"{"skip_id":"","on":true,"n":0}"#,
            ),
        ] {
            assert_eq!(round(text), want, "{text}");
        }
        for bad in [
            r#"{"skip_id":1}"#,
            r#"{"on":"true"}"#,
            r#"{"inner":[]}"#,
            r#"{"inner":{"a":1.0}}"#,
            r#"{"inner":{"b":"x"}}"#,
            r#"[]"#,
            r#"{"n":"1"}"#,
            r#"{} x"#,
        ] {
            assert!(from_str::<Outer>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn broken_text_is_replaced() {
        let read = |t: &str| from_str::<String>(t).unwrap();
        for (text, want) in [
            (r#""\ud83d\ude00""#, "\u{1F600}"),
            (r#""a\ud83d""#, "a\u{FFFD}"),
            (r#""\ud83dA\ude00""#, "\u{FFFD}A\u{FFFD}"),
            (r#""\ud83d\ud83d\ude00""#, "\u{FFFD}\u{1F600}"),
            (r#""\\ud83d""#, "\\ud83d"),
            (r#""\\\ud83d""#, "\\\u{FFFD}"),
        ] {
            assert_eq!(read(text), want, "{text}");
        }
        for bad in [&br#""\ud83""#[..], b"\"\\", br#"{"a":"\ud83d"}"#] {
            assert!(from_slice::<String>(bad).is_err());
        }
        let broken = from_slice::<String>(b"\"a\xe2\x82b\"").unwrap();
        assert_eq!(broken, "a\u{FFFD}\u{FFFD}b");
        assert_eq!(lossy(b"\xf0\x9f"), "\u{FFFD}\u{FFFD}");
        let outer = r#"{"skip_id":"\ud83d","meta":{"\udc00":["\ud800"]},"n":1}"#;
        assert_eq!(
            round(outer),
            "{\"skip_id\":\"\u{FFFD}\",\"meta\":{\"\u{FFFD}\":[\"\u{FFFD}\"]},\"n\":1}"
        );
    }
}
