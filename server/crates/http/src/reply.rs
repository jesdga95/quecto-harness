//! What a handler answers with.

use engine_api::{Class, Error as EngineError};
use hyper::body::{Body as HyperBody, Bytes, Frame, SizeHint};
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Response, StatusCode, header};
use serde::Serialize;
use serde::ser::{Error as _, SerializeMap, Serializer};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

/// A response body: whole, or written as it goes.
pub enum Body {
    Full(Option<Bytes>),
    Stream(mpsc::Receiver<Bytes>),
}

impl HyperBody for Body {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match &mut *self {
            Body::Full(bytes) => Poll::Ready(bytes.take().map(|b| Ok(Frame::data(b)))),
            Body::Stream(rx) => rx
                .poll_recv(cx)
                .map(|next| next.map(|b| Ok(Frame::data(b)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, Body::Full(None))
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Body::Full(bytes) => SizeHint::with_exact(bytes.as_ref().map_or(0, |b| b.len() as u64)),
            Body::Stream(_) => SizeHint::default(),
        }
    }
}

pub type Reply = Response<Body>;

pub fn respond(status: StatusCode, body: impl Into<Bytes>) -> Reply {
    let mut out = Response::new(Body::Full(Some(body.into())));
    *out.status_mut() = status;
    out
}

/// A status with no body and no content type.
pub fn empty(status: StatusCode) -> Reply {
    let mut out = Response::new(Body::Full(None));
    *out.status_mut() = status;
    out
}

pub fn set(reply: &mut Reply, name: HeaderName, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        reply.headers_mut().insert(name, value);
    }
}

pub fn json(status: StatusCode, value: &(impl Serialize + ?Sized)) -> Reply {
    let mut text = gojson::to_string(value).unwrap_or_default();
    text.push('\n');
    json_text(status, text)
}

fn json_text(status: StatusCode, text: String) -> Reply {
    let mut out = respond(status, text);
    set(&mut out, header::CONTENT_TYPE, "application/json");
    out
}

pub fn error(status: StatusCode, message: impl AsRef<str>) -> Reply {
    json(status, &Obj::new().put("error", message.as_ref()))
}

pub fn ok(value: &(impl Serialize + ?Sized)) -> Reply {
    json(StatusCode::OK, value)
}

pub fn done() -> Reply {
    ok(&Obj::new().put("ok", &true))
}

pub fn engine_error(e: &EngineError) -> Reply {
    let status = match e.class {
        Class::Gone => StatusCode::GONE,
        Class::Conflict => StatusCode::CONFLICT,
        Class::NotFound => StatusCode::NOT_FOUND,
        Class::Invalid | Class::Model => StatusCode::BAD_REQUEST,
    };
    error(status, &e.message)
}

/// An object whose keys are written sorted and whose values keep the order
/// their own types declare. Each value is held as the text to send.
#[derive(Default)]
pub struct Obj(BTreeMap<&'static str, String>);

impl Obj {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn put(mut self, key: &'static str, value: &(impl Serialize + ?Sized)) -> Self {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: &'static str, value: &(impl Serialize + ?Sized)) {
        let text = gojson::to_string(value).unwrap_or_else(|_| "null".to_owned());
        self.0.insert(key, text);
    }

    /// `put` for a long array, encoded in parts side by side. The text is the
    /// same as encoding it whole.
    #[must_use]
    pub fn put_long<T: Serialize + Sync>(mut self, key: &'static str, items: &[T]) -> Self {
        if items.len() < LONG {
            self.set(key, items);
        } else {
            self.0.insert(key, encode_in_parts(items));
        }
        self
    }

    /// The object as a reply, joined from its values without reading them again.
    /// Keys are plain names that need no escape.
    pub fn reply(&self) -> Reply {
        let size = self
            .0
            .iter()
            .map(|(k, v)| k.len() + v.len() + 4)
            .sum::<usize>();
        let mut text = String::with_capacity(size + 3);
        text.push('{');
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i > 0 {
                text.push(',');
            }
            for part in ["\"", key, "\":", value] {
                text.push_str(part);
            }
        }
        text.push_str("}\n");
        json_text(StatusCode::OK, text)
    }
}

/// An array at least this long is worth a thread for each part.
const LONG: usize = 1000;
const PARTS: usize = 4;

fn encode_in_parts<T: Serialize + Sync>(items: &[T]) -> String {
    let encode = |part: &[T]| gojson::to_string(part).unwrap_or_else(|_| "[]".to_owned());
    let parts: Vec<String> = std::thread::scope(|scope| {
        let running: Vec<_> = items
            .chunks(items.len().div_ceil(PARTS))
            .map(|part| scope.spawn(move || encode(part)))
            .collect();
        running
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    let mut text = String::with_capacity(parts.iter().map(String::len).sum::<usize>() + 1);
    for part in &parts {
        text.push(if text.is_empty() { '[' } else { ',' });
        text.push_str(&part[1..part.len() - 1]);
    }
    text.push(']');
    text
}

/// For an object inside another value.
impl Serialize for Obj {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            let raw: &RawValue = serde_json::from_str(value).map_err(S::Error::custom)?;
            map.serialize_entry(key, raw)?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_array_reads_the_same_encoded_in_parts() {
        for n in [0, 3, LONG - 1, LONG, LONG + 1, 4 * LONG + 3] {
            let items: Vec<String> = (0..n).map(|i| format!("<{i}>\n")).collect();
            assert_eq!(
                Obj::new().put_long("a", &items).0["a"],
                gojson::to_string(&items).unwrap(),
                "{n}"
            );
        }
    }
}
