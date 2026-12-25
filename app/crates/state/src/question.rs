//! A question as the card reads it, out of the arguments of the call that asked.

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Asked {
    pub question: String,
    pub options: Vec<Choice>,
    pub multi: bool,
}

fn text(o: &Map<String, Value>, key: &str) -> String {
    o.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn objects<'a>(
    o: &'a Map<String, Value>,
    key: &str,
) -> impl Iterator<Item = &'a Map<String, Value>> {
    o.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

pub fn asked(args: &Map<String, Value>) -> Vec<Asked> {
    objects(args, "questions")
        .map(|q| Asked {
            question: text(q, "question"),
            options: objects(q, "options")
                .map(|o| Choice {
                    label: text(o, "label"),
                    description: text(o, "description"),
                })
                .filter(|o| !o.label.is_empty())
                .collect(),
            multi: q.get("multi_select") == Some(&Value::Bool(true)),
        })
        .filter(|q| !q.question.is_empty())
        .collect()
}
