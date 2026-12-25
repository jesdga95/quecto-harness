//! What a turn's records add up to.

use super::entry;
use crate::usage::turn_usage;
use serde_json::json;
use std::time::Duration;
use store::{CallUsage, Entry};

#[test]
fn uncounted_calls_are_named_by_why_they_are_missing() {
    let with = |kind: &str, usage: CallUsage| Entry {
        usage: Some(usage),
        ..entry(kind, "")
    };
    let cut = CallUsage {
        reported: true,
        stopped: true,
        prompt: 900,
        completion: 20,
        ..CallUsage::default()
    };
    let stopped = CallUsage {
        stopped: true,
        ..CallUsage::default()
    };
    let entries = [
        entry("user", ""),
        with("assistant", cut),
        with("status", stopped),
        with("status", CallUsage::default()),
    ];
    let total = turn_usage(&entries, 0);
    let second = Duration::from_secs(1);
    let card = total.fields(3 * second, second, "", "").expect("a card");
    assert_eq!(card["requests"], json!(3));
    assert_eq!(card["unrecorded"], json!(2));
    assert_eq!(card["stopped"], json!(1));
    assert_eq!(card["tokens"], json!(20));
    assert_eq!(card["input_tokens"], json!(900));
}
