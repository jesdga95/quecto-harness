//! Numbers, names and labels as the screens write them.

use client::Model;
use client::js::{is_space, round, trim as js_trim};
use client::protocol::Effort;

/// Token counts read as thousands, then millions.
pub fn k(n: i64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let (v, unit) = if n < 1_000_000 {
        (n as f64 / 1000.0, "k")
    } else {
        (n as f64 / 1_000_000.0, "M")
    };
    if v < 10.0 {
        format!("{}{unit}", fixed1(v))
    } else {
        format!("{}{unit}", round(v))
    }
}

/// toFixed(1), which rounds an exact half upwards where `{:.1}` rounds to even.
fn fixed1(v: f64) -> String {
    // Only a multiple of a quarter can sit exactly halfway.
    if (v * 4.0).fract() == 0.0 && (v * 2.0).fract() != 0.0 {
        format!("{:.1}", v + 0.001)
    } else {
        format!("{v:.1}")
    }
}

/// How long a turn took.
pub fn duration(ms: f64) -> String {
    if ms < 1000.0 {
        return format!("{}ms", round(ms));
    }
    let secs = ms / 1000.0;
    if secs < 60.0 {
        return if secs < 10.0 {
            format!("{}s", fixed1(secs))
        } else {
            format!("{}s", round(secs))
        };
    }
    format!("{}m {}s", (secs / 60.0).floor() as i64, round(secs % 60.0))
}

/// How long a command has been running, or was given.
pub fn clock_label(seconds: f64) -> String {
    let whole = round(seconds).max(0);
    match (whole / 60, whole % 60) {
        (0, _) => format!("{whole}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m {s}s"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Crit,
}

pub fn level(ratio: f64) -> Level {
    if ratio >= 0.8 {
        Level::Crit
    } else if ratio >= 0.6 {
        Level::Warn
    } else {
        Level::Ok
    }
}

pub fn file_name(path: &str) -> &str {
    path.split('/').rfind(|p| !p.is_empty()).unwrap_or(path)
}

/// The extension, as the label on an attachment tile.
pub fn file_kind(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => name[dot + 1..]
            .chars()
            .take(4)
            .collect::<String>()
            .to_uppercase(),
        _ => "FILE".into(),
    }
}

pub fn bytes(n: i64) -> String {
    const MB: i64 = 1024 * 1024;
    if n < 1024 {
        format!("{n} b")
    } else if n < MB {
        format!("{} kb", round(n as f64 / 1024.0))
    } else {
        format!("{} mb", round(n as f64 / MB as f64))
    }
}

pub fn short_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/Users/") {
        let end = rest.find('/').unwrap_or(rest.len());
        if end > 0 {
            return format!("~{}", &rest[end..]);
        }
    }
    path.to_owned()
}

/// The time of day in the system's zone, with the date before it when it is
/// not today.
pub fn time_of(ms: i64) -> String {
    let at = |ms| {
        jiff::Timestamp::from_millisecond(ms)
            .ok()
            .map(|t| t.to_zoned(jiff::tz::TimeZone::system()))
    };
    let Some(when) = at(ms) else {
        return String::new();
    };
    let time = when.strftime("%-I:%M %p").to_string();
    if at(crate::client::clock::now_ms()).is_some_and(|now| now.date() == when.date()) {
        time
    } else {
        format!("{}, {time}", when.strftime("%b %-d"))
    }
}

/// Age of a session, short enough for a sidebar row. Both are epoch milliseconds.
pub fn since(then: i64, now: i64) -> String {
    let min = round((now - then) as f64 / 60000.0);
    if min < 1 {
        return "Now".into();
    }
    if min < 60 {
        return format!("{min}min");
    }
    let hours = round(min as f64 / 60.0);
    if hours < 24 {
        format!("{hours}h")
    } else {
        format!("{}d", round(hours as f64 / 24.0))
    }
}

pub fn effort_label(effort: &str) -> &'static str {
    match effort {
        "auto" => "Auto",
        "off" => "Off",
        "low" => "Low",
        "high" => "High",
        "xhigh" => "Extra high",
        _ => "Medium",
    }
}

/// Every thinking level, in the order they are offered.
pub const EFFORTS: [Effort; 6] = [
    Effort::Auto,
    Effort::Off,
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
];

/// Those the model takes, and the one already chosen.
pub fn effort_choices(model: Option<&Model>, chosen: &str) -> Vec<Effort> {
    match model.and_then(|m| m.efforts.as_ref()) {
        None => EFFORTS.to_vec(),
        Some(have) => EFFORTS
            .iter()
            .filter(|e| have.contains(e) || e.as_str() == chosen)
            .cloned()
            .collect(),
    }
}

pub fn effort_note(model: Option<&Model>, effort: &str) -> &'static str {
    match model.and_then(|m| m.efforts.as_ref()) {
        Some(have) if !have.iter().any(|e| e.as_str() == effort) => {
            "This model does not take this level"
        }
        _ => effort_hint(effort),
    }
}

pub fn effort_hint(effort: &str) -> &'static str {
    match effort {
        "auto" => "Leave it to the model template",
        "off" => "Ask the model not to think",
        "low" => "Short thinking",
        "high" => "Long thinking",
        "xhigh" => "As much as the model wants",
        _ => "A working amount",
    }
}

pub fn first_sentence(text: &str) -> &str {
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?') && chars.peek().is_some_and(|(_, n)| is_space(*n)) {
            return if at > 0 { &text[..=at] } else { text };
        }
    }
    text
}

/// The opening of the newest finished paragraph of a thought still being written.
pub fn latest_sentence(text: &str) -> &str {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut done = None;
    let mut start = 0;
    let mut at = 0;
    for (i, line) in lines.iter().enumerate() {
        // A blank line that is neither first nor last ends a paragraph.
        if i > 0 && i + 1 < lines.len() && js_trim(line).is_empty() {
            let paragraph = &text[start..at];
            if !js_trim(paragraph).is_empty() {
                done = Some(paragraph);
            }
            start = at + line.len() + 1;
        }
        at += line.len() + 1;
    }
    first_sentence(js_trim(done.unwrap_or(text)))
}

pub fn first_line(text: &str) -> &str {
    js_trim(text.split('\n').next().unwrap_or(""))
}

pub fn status_label(status: &str) -> &'static str {
    match status {
        "idle" => "Done",
        "loading" => "Loading",
        "thinking" => "Starting",
        "streaming" => "Writing",
        "running" => "Running",
        "waiting" => "Waiting on you",
        "compacting" => "Compacting",
        _ => "Working",
    }
}

/// `ls` must end as a word, so that `lsof` is not a listing.
fn command_is(command: &str, start: &str) -> bool {
    let word = |rest: &str| {
        start == "ls" && rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
    };
    command.strip_prefix(start).is_some_and(|rest| !word(rest))
}

/// A plain description of a command, or the command itself.
pub fn describe_command(command: &str) -> &str {
    [
        ("ls", "List the project root"),
        ("go build", "Build the module"),
        ("go test", "Run the package tests"),
        ("git status", "Check the working tree"),
    ]
    .iter()
    .find(|(start, _)| command_is(command, start))
    .map_or(command, |(_, says)| says)
}

/// What to say about an address that was asked what it holds, empty when it
/// answered with models.
pub fn probe_message(
    models: usize,
    detect_kind: &str,
    detect_error: &str,
    models_kind: &str,
    models_error: &str,
    has_key: bool,
) -> String {
    let kinds = [detect_kind, models_kind];
    let said = if kinds.contains(&"unreachable") || kinds.contains(&"canceled") {
        "Nothing answered at that address."
    } else if kinds.contains(&"auth") {
        if has_key {
            "That server refused the API key."
        } else {
            "That server needs an API key."
        }
    } else if models > 0 {
        ""
    } else if !models_error.is_empty() {
        models_error
    } else if !detect_error.is_empty() {
        detect_error
    } else {
        "That address answered with no model list. Type the model id."
    };
    said.to_owned()
}

pub fn search_provider_label(name: &str) -> &str {
    if name == "exa" { "Exa" } else { name }
}

pub fn search_provider_hint(name: &str) -> &'static str {
    match name {
        "exa" => "Searches the open web. Its address and key are set in the card below.",
        _ => "Searches the open web.",
    }
}

/// A count written out in full, grouped in threes.
pub fn full(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
