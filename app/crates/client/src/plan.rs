//! A plan in its sections, as the draft and the card read it.

use crate::js;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Assignment {
    pub agent: i64,
    pub label: String,
    pub goal: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub title: String,
    pub goal: String,
    pub code: Vec<String>,
    pub tests: Vec<String>,
    pub validation: Vec<String>,
    pub migration: String,
    pub risks: Vec<String>,
    pub steps: Vec<String>,
    /// Who writes which file. Agent 0 is the one that planned.
    pub execution: Vec<Assignment>,
    pub open: Vec<String>,
    /// An optional self-contained HTML page showing how the change will look.
    pub preview: String,
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str)
        .map(|s| js::trim(s).to_owned())
        .unwrap_or_default()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(a)) = v else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_str)
        .filter(|s| !js::trim(s).is_empty())
        .map(str::to_owned)
        .collect()
}

fn assignments(v: Option<&Value>) -> Vec<Assignment> {
    let Some(Value::Array(a)) = v else {
        return Vec::new();
    };
    a.iter()
        .filter_map(|a| {
            Some(Assignment {
                agent: a.get("agent")?.as_f64()? as i64,
                label: text(a.get("label")),
                goal: text(a.get("goal")),
            })
        })
        .collect()
}

/// Reads a plan from its wire form. None for anything but an object.
pub fn to_plan(wire: &Value) -> Option<Plan> {
    let w = wire.as_object()?;
    Some(Plan {
        title: text(w.get("title")),
        goal: text(w.get("goal")),
        code: strings(w.get("code")),
        tests: strings(w.get("tests")),
        validation: strings(w.get("validation")),
        migration: text(w.get("migration")),
        risks: strings(w.get("risks")),
        steps: strings(w.get("steps")),
        execution: assignments(w.get("execution")),
        open: strings(w.get("open")),
        preview: text(w.get("preview")),
    })
}

/// The sections a write_plan call sent, in the order the plan holds them.
pub fn sections_of(args: &Map<String, Value>) -> Vec<&'static str> {
    [
        "title",
        "goal",
        "code",
        "tests",
        "validation",
        "migration",
        "risks",
        "steps",
        "execution",
        "open",
        "preview",
    ]
    .into_iter()
    .filter(|k| args.contains_key(*k))
    .collect()
}
