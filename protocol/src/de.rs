use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;

/// A JSON object kept in key order, so it serialises the same in every build.
pub type Map = BTreeMap<String, Value>;

/// A field that tells a missing key from an explicit null.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Maybe<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<T> Maybe<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Maybe::Value(v) => Some(v),
            _ => None,
        }
    }
    pub fn is_absent(&self) -> bool {
        matches!(self, Maybe::Absent)
    }
}

impl<T> From<Option<T>> for Maybe<T> {
    fn from(v: Option<T>) -> Self {
        v.map_or(Maybe::Null, Maybe::Value)
    }
}

impl<T: Serialize> Serialize for Maybe<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Maybe::Value(v) => v.serialize(s),
            _ => s.serialize_none(),
        }
    }
}

/// A request field: a value of the wrong type is an error, null is Null.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Maybe<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Option::<T>::deserialize(d)?.into())
    }
}

/// Reads a response value, or None when it has the wrong shape.
pub trait Lenient: Sized {
    fn from_value(v: Value) -> Option<Self>;
}

impl Lenient for String {
    fn from_value(v: Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
}
impl Lenient for bool {
    fn from_value(v: Value) -> Option<Self> {
        v.as_bool()
    }
}
impl Lenient for i64 {
    fn from_value(v: Value) -> Option<Self> {
        v.as_i64().or_else(|| {
            v.as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() < 9e15)
                .map(|f| f as i64)
        })
    }
}
impl Lenient for f64 {
    fn from_value(v: Value) -> Option<Self> {
        v.as_f64()
    }
}
impl Lenient for Value {
    fn from_value(v: Value) -> Option<Self> {
        Some(v)
    }
}
impl<T: Lenient> Lenient for Option<T> {
    fn from_value(v: Value) -> Option<Self> {
        match v {
            Value::Null => Some(None),
            v => T::from_value(v).map(Some),
        }
    }
}
impl<T: Lenient> Lenient for Maybe<T> {
    fn from_value(v: Value) -> Option<Self> {
        match v {
            Value::Null => Some(Maybe::Null),
            v => T::from_value(v).map(Maybe::Value),
        }
    }
}
/// A list drops the elements it cannot read and keeps the rest.
impl<T: Lenient> Lenient for Vec<T> {
    fn from_value(v: Value) -> Option<Self> {
        match v {
            Value::Array(a) => Some(a.into_iter().filter_map(T::from_value).collect()),
            _ => None,
        }
    }
}
impl<T: Lenient> Lenient for BTreeMap<String, T> {
    fn from_value(v: Value) -> Option<Self> {
        match v {
            Value::Object(o) => Some(
                o.into_iter()
                    .filter_map(|(k, v)| Some((k, T::from_value(v)?)))
                    .collect(),
            ),
            _ => None,
        }
    }
}

pub fn lenient<'de, D: Deserializer<'de>, T: Lenient + Default>(d: D) -> Result<T, D::Error> {
    Ok(T::from_value(Value::deserialize(d)?).unwrap_or_default())
}

/// Request fields Go reads into a plain value, where null leaves the zero value.
pub fn null_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Go's omitempty: false, zero, an empty string, list or map, and nil.
pub fn empty<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Go writes a whole float without a decimal point.
pub fn go_f64<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

struct Float<'a>(&'a f64);
impl Serialize for Float<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        go_f64(self.0, s)
    }
}

pub fn go_opt_f64<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    v.as_ref().map(Float).serialize(s)
}

pub fn go_maybe_f64<S: Serializer>(v: &Maybe<f64>, s: S) -> Result<S::Ok, S::Error> {
    v.value().map(Float).serialize(s)
}

/// A response struct: every field reads leniently and a missing one is its default.
macro_rules! wire {
    ($($(#[$m:meta])* pub struct $name:ident { $($(#[$fm:meta])* pub $f:ident: $t:ty,)* })*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(default)]
        pub struct $name {
            $($(#[$fm])* #[serde(deserialize_with = "crate::de::lenient")] pub $f: $t,)*
        }
        impl $crate::Lenient for $name {
            fn from_value(v: serde_json::Value) -> Option<Self> {
                if !v.is_object() { return None; }
                serde_json::from_value(v).ok()
            }
        }
    )*};
}

/// A request body: a wrong type is refused, unknown fields are ignored.
macro_rules! request {
    ($($(#[$m:meta])* pub struct $name:ident { $($(#[$fm:meta])* pub $f:ident: $t:ty,)* })*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(default)]
        pub struct $name {
            $($(#[$fm])* pub $f: $t,)*
        }
    )*};
}

/// A string with known values that keeps any other one as it came.
macro_rules! open_enum {
    ($($(#[$m:meta])* pub enum $name:ident { $($v:ident = $s:literal,)* })*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum $name { $($v,)* Other(String) }
        impl $name {
            pub fn as_str(&self) -> &str {
                match self { $(Self::$v => $s,)* Self::Other(s) => s }
            }
        }
        impl Default for $name {
            fn default() -> Self { Self::from("") }
        }
        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s { $($s => Self::$v,)* other => Self::Other(other.to_owned()) }
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Ok(Self::from(Option::<String>::deserialize(d)?.unwrap_or_default().as_str()))
            }
        }
        impl $crate::Lenient for $name {
            fn from_value(v: serde_json::Value) -> Option<Self> {
                v.as_str().map(Self::from)
            }
        }
    )*};
}
