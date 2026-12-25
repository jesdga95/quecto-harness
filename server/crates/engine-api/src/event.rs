//! One event of a session's stream, and where events go.

use serde::Serialize;
use serde_json::Value;
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// An event's name and its fields. A field is encoded when it is added, so a
/// struct keeps the order its fields are declared in.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: &'static str,
    pub fields: BTreeMap<&'static str, Box<RawValue>>,
}

impl Event {
    pub fn new(kind: &'static str) -> Self {
        Self {
            kind,
            fields: BTreeMap::new(),
        }
    }

    /// Adds a field. A value JSON cannot hold is written as null.
    #[must_use]
    pub fn field(mut self, name: &'static str, value: &(impl Serialize + ?Sized)) -> Self {
        let text = gojson::to_string(value).unwrap_or_else(|_| "null".to_owned());
        if let Ok(raw) = RawValue::from_string(text) {
            self.fields.insert(name, raw);
        }
        self
    }

    /// The `text` field of a streamed fragment.
    pub fn text(&self) -> Option<String> {
        serde_json::from_str(self.fields.get("text")?.get()).ok()
    }

    pub fn value(&self, name: &str) -> Option<Value> {
        serde_json::from_str(self.fields.get(name)?.get()).ok()
    }
}

/// The transport that fans events out. The engine publishes while it holds a
/// session, so an implementation never calls back into the engine.
pub trait Publisher: Send + Sync {
    fn publish(&self, session: &str, event: Event);
    /// Sends any held text and returns the number of the last event.
    fn mark(&self, session: &str) -> i64;
    /// Forgets a deleted session and closes its readers.
    fn drop_session(&self, session: &str);
}
