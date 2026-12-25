//! What model calls spent: one record per call, summed over a turn.

use crate::session::{Meta, flag, meta_int};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use store::{CallUsage, Entry};

/// The index of the message this turn answers: the newest user entry that is
/// neither one picked up off the queue nor a nudge to carry on with a plan.
pub(crate) fn turn_start(entries: &[Entry]) -> usize {
    entries
        .iter()
        .rposition(|e| e.kind == "user" && !flag(e, "steer") && !flag(e, "continue"))
        .unwrap_or(0)
}

/// The entry a turn's totals belong on: the last reply it wrote.
pub(crate) fn turn_end(entries: &[Entry], from: usize) -> Option<usize> {
    let after = entries.iter().enumerate().skip(from + 1);
    after
        .rev()
        .find(|(_, e)| e.kind == "assistant")
        .map(|(i, _)| i)
}

/// What a call measured of the server's speed, where it reported any.
type Speed = Option<(i64, i64, i64)>;

/// What a turn spent, summed over the calls its entries recorded.
#[derive(Debug, Default)]
pub(crate) struct TurnUsage {
    pub calls: i64,
    /// Calls missing from the sums because their server named no counts, and
    /// the ones among them that this harness cut short.
    unrecorded: i64,
    stopped: i64,
    prompt: i64,
    completion: i64,
    cached: Option<i64>,
    /// The prompt of the last measured call that was not a summary.
    window: i64,
    first_ms: i64,
    gen_ms: i64,
    total_ms: i64,
    /// The rate a server named, read only where no generating time was measured.
    per_second: f64,
    /// Each call in order, with the context before and after a summary.
    each: Vec<(CallUsage, Speed)>,
}

/// Sums the records the entries after `from` carry.
pub(crate) fn turn_usage(entries: &[Entry], from: usize) -> TurnUsage {
    let mut u = TurnUsage::default();
    for e in entries.iter().skip(from + 1) {
        let Some(c) = &e.usage else { continue };
        u.calls += 1;
        let cut = match (meta_int(e, "before"), meta_int(e, "after")) {
            (Some(before), Some(after)) if c.compaction => Some((before, after, e.seq)),
            _ => None,
        };
        u.each.push((c.clone(), cut));
        if !c.reported {
            u.unrecorded += 1;
            u.stopped += i64::from(c.stopped);
            continue;
        }
        u.prompt += c.prompt;
        u.completion += c.completion;
        if let Some(cached) = c.cached {
            *u.cached.get_or_insert(0) += cached;
        }
        u.first_ms += c.first_ms;
        u.gen_ms += c.gen_ms;
        u.total_ms += c.total_ms;
        if c.per_second > 0.0 {
            u.per_second = c.per_second;
        }
        if !c.compaction {
            u.window = c.prompt;
        }
    }
    u
}

pub(crate) fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

impl TurnUsage {
    /// The turn's totals for the entry that ends it and for the done event.
    /// None says the turn recorded no call.
    pub fn fields(&self, wall: Duration, tool: Duration, agent: &str, model: &str) -> Option<Meta> {
        if self.calls == 0 {
            return None;
        }
        let secs = self.gen_ms as f64 / 1000.0;
        let rate = if secs > 0.0 {
            self.completion as f64 / secs
        } else {
            self.per_second.max(0.0)
        };
        let mut fields = vec![
            ("tokens", json!(self.completion)),
            ("input_tokens", json!(self.prompt)),
            ("ms", json!(millis(wall))),
            ("llm_ms", json!(self.total_ms)),
            ("gen_ms", json!(self.gen_ms)),
            ("first_ms", json!(self.first_ms)),
            ("tool_ms", json!(millis(tool))),
            ("tok_per_s", json!(rate)),
            ("requests", json!(self.calls)),
            ("per_request", self.rows()),
        ];
        if self.window > 0 {
            fields.push(("window_tokens", json!(self.window)));
        }
        if let Some(cached) = self.cached {
            fields.push(("cached_tokens", json!(cached)));
        }
        if self.unrecorded > 0 {
            fields.push(("unrecorded", json!(self.unrecorded)));
        }
        if self.stopped > 0 {
            fields.push(("stopped", json!(self.stopped)));
        }
        if !agent.is_empty() {
            fields.push(("agent", json!(agent)));
        }
        if !model.is_empty() {
            fields.push(("model", json!(model)));
        }
        Some(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    /// Each call of the turn. A count the server did not report is left out,
    /// and so is a summary's prompt.
    fn rows(&self) -> Value {
        let row = |(c, cut): &(CallUsage, Option<(i64, i64, i64)>)| {
            let mut row = json!({"first_ms": c.first_ms, "gen_ms": c.gen_ms});
            if let Some((before, after, seq)) = cut {
                row["before"] = json!(before);
                row["after"] = json!(after);
                row["seq"] = json!(seq);
            }
            if c.reported {
                row["tokens"] = json!(c.completion);
                if !c.compaction && c.prompt > 0 {
                    row["window_tokens"] = json!(c.prompt);
                }
            }
            row
        };
        Value::Array(self.each.iter().map(row).collect())
    }
}

/// What one request measured and reported. `first` is when it began to
/// produce, and `stopped` is set where this harness ended the call.
pub(crate) fn call_usage(
    res: &llm::Reply,
    sent: Instant,
    first: Option<Instant>,
    tool_tokens: i64,
    stopped: bool,
) -> CallUsage {
    let mut u = CallUsage {
        stopped,
        total_ms: millis(sent.elapsed()),
        tool_tokens,
        ..CallUsage::default()
    };
    if let Some(first) = first {
        u.first_ms = millis(first.saturating_duration_since(sent));
        u.gen_ms = millis(first.elapsed());
    }
    if let Some(r) = &res.usage {
        u.reported = true;
        u.prompt = r.prompt_tokens;
        u.completion = r.completion_tokens;
        u.cached = r.cached_tokens;
    }
    if let Some(t) = &res.timings
        && t.predicted_per_second > 0.0
    {
        u.per_second = t.predicted_per_second;
    }
    u
}
