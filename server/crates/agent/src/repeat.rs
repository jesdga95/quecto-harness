//! Counts the identical tool calls a turn makes in a row, and the reads of one
//! file in a row whatever their ranges.

use llm::ToolCall;
use serde_json::Value;

/// Calls that change only the session's own records and are made again by
/// design: they neither count nor break a run.
const UNTRACKED: [&str; 2] = ["todo_write", "write_plan"];

#[derive(Debug, Default)]
pub(crate) struct Repeats {
    key: String,
    n: usize,
    path: String,
    reads: usize,
}

tools::args! {
    pub struct PathArg("struct { Path string \"json:\\\"path\\\"\" }") {
        pub path: String => "path",
    }
}

impl Repeats {
    /// Counts one call and answers with the note its result carries, empty
    /// below the thresholds.
    pub fn see(&mut self, call: &ToolCall) -> String {
        let name = call.function.name.as_str();
        if UNTRACKED.contains(&name) {
            return String::new();
        }
        let key = format!("{name}\0{}", canonical(&call.function.arguments));
        if key == self.key {
            self.n += 1;
        } else {
            (self.key, self.n) = (key, 1);
        }
        let path = read_path(call);
        if !path.is_empty() && path == self.path {
            self.reads += 1;
        } else {
            (self.path, self.reads) = (path, 1);
        }
        let n = self.n;
        if n == 3 {
            return prompts::repeat(name, n, false);
        }
        if n == 5 || n >= 8 {
            return prompts::repeat(name, n, true);
        }
        let reads = self.reads;
        if !self.path.is_empty() && (reads == 4 || reads == 6 || reads >= 8) {
            return prompts::reread(&self.path, reads);
        }
        String::new()
    }

    /// Starts again, for when a message from outside the turn arrives and may
    /// have changed what a call would find.
    pub fn reset(&mut self) {
        *self = Repeats::default();
    }
}

/// The file a read call names, empty for any other call.
fn read_path(call: &ToolCall) -> String {
    if call.function.name != "read" {
        return String::new();
    }
    let (args, failure): (PathArg, _) = tools::args::read(&call.function.arguments, false);
    if failure.is_some() {
        return String::new();
    }
    args.path
}

/// Arguments with their keys sorted and numbers read as floats. Arguments that
/// do not decode are compared as they were sent.
fn canonical(raw: &str) -> String {
    fn floats(v: &mut Value) {
        match v {
            Value::Number(n) => {
                if let Some(f) = n.as_f64().and_then(serde_json::Number::from_f64) {
                    *n = f;
                }
            }
            Value::Array(list) => list.iter_mut().for_each(floats),
            Value::Object(map) => map.values_mut().for_each(floats),
            _ => {}
        }
    }
    let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
        return raw.to_owned();
    };
    floats(&mut v);
    v.to_string()
}
