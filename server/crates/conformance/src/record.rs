//! Turns what a run did into its recording, replacing what differs between two
//! correct runs.

use crate::run::{Event, Run};
use aws_lc_rs::digest;
use gostd::Time;
use gostd::time::days;
use regex::bytes::{Captures, Regex, RegexBuilder};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::LazyLock;

type Bytes = Vec<u8>;

pub fn sha256(data: &[u8]) -> String {
    let sum = digest::digest(&digest::SHA256, data);
    sum.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A pattern over bytes, with the ASCII meaning of the character classes.
pub fn pattern(source: &str) -> Regex {
    RegexBuilder::new(source)
        .unicode(false)
        .build()
        .expect("a fixed pattern")
}

macro_rules! patterns {
    ($($name:ident = $source:literal;)*) => {$(
        static $name: LazyLock<Regex> = LazyLock::new(|| pattern($source));
    )*};
}

patterns! {
    ID = r"(sess|file|agt)_[a-z2-7]{16}|(perm|ask)_[a-z2-7]{12}|qh-[A-Z2-7]{26}";
    SPILL = r"\bbash-\d+\.txt";
    HEX_ID = r#""(?:id|routine|routine_id)": ?"([0-9a-f]{16})""#;
    TIME = r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)";
    TIMED = r#","(first_ms|gen_ms|total_ms)": ?[0-9]+"#;
    TAKEN = r#"("queued":false,"seq":[0-9]+,"state":)"(preflight|loading|streaming|executing|final|failed|idle)""#;
    SLOTS = r"\d+ of its (\d+) slots in use";
    LAST_SEQ = r#""last_seq": ?[0-9]+"#;
    MS = r#""([a-z_]*_ms|ms|per_second|tok_per_s)": ?-?[0-9.e+-]+"#;
    UNIX = r#""(started_at|started|ended_at|mtime|modified|at_ms)": ?\d{9,}"#;
    PID = r#""pid": ?\d+|\bpid \d+"#;
    NEXT_RUN = r"next run (\d{4}-\d\d-\d\d) (\d\d:\d\d)";
    SIZE = r#"("messages": ?[0-9]+,"bytes": ?)[1-9][0-9]*"#;
    PROC_ID = r#""id":"p-\d+""#;
    CHILD = r#""session":"<sess:\d+>""#;
}

pub fn hex_id(text: &[u8]) -> Option<String> {
    let found = HEX_ID.captures(text)?;
    Some(lossy(&found[1]))
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

pub fn replace(hay: &[u8], from: &[u8], to: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(hay.len());
    let mut at = 0;
    while at < hay.len() {
        if !from.is_empty() && hay[at..].starts_with(from) {
            out.extend(to);
            at += from.len();
        } else {
            out.push(hay[at]);
            at += 1;
        }
    }
    out
}

fn reason(mark: &str) -> &'static str {
    match mark {
        "<root>" => "temporary folder of the run",
        "<runner>" => "path of this program, which serves as the stdio MCP server",
        "<model>" => "address of the scripted model server, whose port is chosen per run",
        "<server>" => "address of the server under test, whose port is chosen per run",
        "<id>" => {
            "random ids, numbered in order of first appearance so that reuse is still checked"
        }
        "<time>" => "wall clock timestamps",
        "<today>" => "the calendar day, which the system prompt and search results carry",
        "<next day>" => "the day a new routine first runs, replaced only when it is the right one",
        "<n>" => {
            "event sequence numbers, which count text frames whose boundaries depend on a timer"
        }
        "<state>" => "how far a turn had got when the message that started it was answered",
        "<slots>" => {
            "how many slots were taken when one of several subagents started at once was answered"
        }
        "<ms>" => "measured durations and rates",
        "<timing keys>" => {
            "first_ms, gen_ms and total_ms are removed, since each is left out when under a millisecond"
        }
        "<pid>" => "process ids",
        "<bytes>" => {
            "size of a session file, which varies with the digits of its timestamps and durations"
        }
        _ => "",
    }
}

struct Normaliser {
    pairs: Vec<(String, &'static str)>,
    ids: HashMap<Bytes, String>,
    counts: HashMap<String, usize>,
    used: BTreeSet<&'static str>,
    hex: Vec<Bytes>,
    today: Vec<String>,
    /// When the run started, which decides what comes next.
    began: i64,
}

impl Normaliser {
    fn id(&mut self, kind: &str, value: &[u8]) -> String {
        if let Some(got) = self.ids.get(value) {
            return got.clone();
        }
        let count = self.counts.entry(kind.into()).or_default();
        *count += 1;
        let name = format!("<{kind}:{count}>");
        self.ids.insert(value.to_vec(), name.clone());
        self.used.insert("<id>");
        name
    }

    fn swap(
        &mut self,
        s: &mut Bytes,
        re: &Regex,
        mark: &'static str,
        with: impl FnMut(&Captures) -> Bytes,
    ) {
        if re.is_match(s) {
            *s = re.replace_all(s, with).into_owned();
            self.used.insert(mark);
        }
    }

    fn apply(&mut self, text: &[u8]) -> Bytes {
        let mut s = text.to_vec();
        for i in 0..self.pairs.len() {
            let (from, to) = &self.pairs[i];
            if crate::fake::contains(&s, from.as_bytes()) {
                s = replace(&s, from.as_bytes(), to.as_bytes());
                self.used.insert(to);
            }
        }
        let found: Vec<Bytes> = HEX_ID.captures_iter(&s).map(|c| c[1].to_vec()).collect();
        for h in found {
            self.id("hex", &h);
            if !self.hex.contains(&h) {
                self.hex.push(h);
            }
        }
        for h in &self.hex {
            s = replace(&s, h, self.ids[h].as_bytes());
        }
        self.swap(&mut s, &TIMED, "<timing keys>", |_| Vec::new());
        s = ID
            .replace_all(&s, |c: &Captures| {
                let value = &c[0];
                let kind = match value.iter().position(|b| *b == b'_') {
                    Some(at) => lossy(&value[..at]),
                    None => "qh".into(),
                };
                self.id(&kind, value).into_bytes()
            })
            .into_owned();
        s = SPILL
            .replace_all(&s, |c: &Captures| {
                format!("bash-{}.txt", self.id("spill", &c[0])).into_bytes()
            })
            .into_owned();
        self.swap(&mut s, &TIME, "<time>", |_| b"<time>".to_vec());
        // Before the calendar day, which may be the same text.
        let mut next = false;
        s = NEXT_RUN
            .replace_all(&s, |c: &Captures| {
                let clock = lossy(&c[2]);
                if !comes_next(self.began, &lossy(&c[1]), &clock) {
                    return c[0].to_vec();
                }
                next = true;
                format!("next run <next day> {clock}").into_bytes()
            })
            .into_owned();
        if next {
            self.used.insert("<next day>");
        }
        for day in &self.today {
            if crate::fake::contains(&s, day.as_bytes()) {
                s = replace(&s, day.as_bytes(), b"<today>");
                self.used.insert("<today>");
            }
        }
        let keep = |c: &Captures, tail: &str| [&c[1], tail.as_bytes()].concat();
        // The name of a field, up to its colon, and then the mark.
        let field = |c: &Captures, mark: &str| {
            let name = c[0].split(|b| *b == b':').next().unwrap_or_default();
            [name, b":", mark.as_bytes()].concat()
        };
        self.swap(&mut s, &TAKEN, "<state>", |c| keep(c, "<state>"));
        self.swap(&mut s, &SLOTS, "<slots>", |c| {
            format!("<slots> of its {} slots in use", lossy(&c[1])).into_bytes()
        });
        self.swap(&mut s, &LAST_SEQ, "<n>", |_| br#""last_seq":<n>"#.to_vec());
        self.swap(&mut s, &MS, "<ms>", |c| field(c, "<ms>"));
        self.swap(&mut s, &UNIX, "<time>", |c| field(c, "<time>"));
        self.swap(&mut s, &PID, "<pid>", |c| {
            if c[0].starts_with(b"pid ") {
                b"pid <pid>".to_vec()
            } else {
                br#""pid":<pid>"#.to_vec()
            }
        });
        self.swap(&mut s, &SIZE, "<bytes>", |c| keep(c, "<bytes>"));
        s
    }
}

/// Whether a routine saved during a run could first run at that day and time:
/// the next such time, or the coming Friday, the only weekday asked for.
fn comes_next(began: i64, day: &str, clock: &str) -> bool {
    let Some(at) = Time::parse(&format!("{day}T{clock}:00Z")) else {
        return false;
    };
    let ahead = at.unix() - began.div_euclid(60) * 60;
    if ahead <= 0 || ahead > 7 * 86_400 {
        return false;
    }
    let friday = (at.unix().div_euclid(86_400) + days(1970, 1, 1) + 4) % 7 == 5;
    ahead <= 86_400 || friday
}

fn date(t: Time) -> String {
    let (y, m, d, ..) = t.civil();
    format!("{y:04}-{m:02}-{d:02}")
}

/// Keeps a recording readable while still pinning every byte of a long body by
/// its digest.
fn clip(s: Bytes) -> Bytes {
    if s.len() <= 20000 {
        return s;
    }
    let note = format!("...({} bytes, sha256 {})", s.len(), sha256(&s));
    [&s[..2000], note.as_bytes()].concat()
}

fn kind(line: &[u8]) -> &[u8] {
    line.split(|b| *b == b' ').next().unwrap_or_default()
}

/// Groups the trailing child events by child, keeping each child's order.
fn by_child(lines: &mut [Bytes]) {
    let from = lines
        .iter()
        .rposition(|l| !l.starts_with(b"child "))
        .map_or(0, |i| i + 1);
    // The parent announces a child while the child is already running, so the
    // announcement is put first.
    lines[from..].sort_by_cached_key(|s| {
        let announced = crate::fake::contains(s, br#""call_id":"#);
        let child = CHILD.find(s).map_or(&b""[..], |m| m.as_bytes());
        [child, if announced { b"0" } else { b"1" }].concat()
    });
}

/// The saved sessions, the ones a person started by age and then subagents by
/// title, since subagents started at once have no order.
fn session_order(home: &Path) -> Vec<String> {
    let mut paths: Vec<_> = fs::read_dir(home.join("sessions"))
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("sess_") && name.ends_with(".json")
        })
        .collect();
    paths.sort();
    let mut all = Vec::new();
    for path in paths {
        let saved: Value =
            serde_json::from_slice(&fs::read(path).unwrap_or_default()).unwrap_or_default();
        let id = saved["id"].as_str().unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let parent = saved["parent"].as_str().unwrap_or_default();
        let key = if parent.is_empty() {
            let Some(created) = saved["created"]
                .as_str()
                .map_or(Some(Time::default()), Time::parse)
            else {
                continue;
            };
            (0, created.unix(), created.nanos(), String::new())
        } else {
            (1, 0, 0, saved["title"].as_str().unwrap_or_default().into())
        };
        all.push((key, id.to_owned()));
    }
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, id)| id).collect()
}

/// Sorts lines as if every random id were the same, so that the order, and the
/// numbering that follows it, does not depend on the ids.
fn sort_blind(lines: &mut [Bytes]) {
    lines.sort_by_cached_key(|l| ID.replace_all(l, &b"id"[..]).into_owned());
}

/// Joins the text frames of one run, whose boundaries depend on a timer, blanks
/// event numbers and puts what runs beside a turn after it.
pub fn merge(events: &[Event], omit: &[&str]) -> Vec<Bytes> {
    let mut out: Vec<Event> = Vec::new();
    for event in events {
        let data = blank_seq(&event.data);
        let text = |d: &str| {
            let rest = d.strip_prefix(r#"{"seq":<n>,"text":""#)?;
            let end = format!(r#"","type":"{}"}}"#, event.kind);
            Some(rest.strip_suffix(&end)?.to_owned())
        };
        if let Some(last) = out.last_mut()
            && matches!(event.kind.as_str(), "delta" | "reasoning")
            && last.kind == event.kind
            && let (Some(a), Some(b)) = (text(&last.data), text(&data))
        {
            last.data = format!(r#"{{"seq":<n>,"text":"{a}{b}","type":"{}"}}"#, event.kind);
            continue;
        }
        out.push(Event {
            kind: event.kind.clone(),
            data,
        });
    }
    let (mut lines, mut children, mut procs) = (Vec::new(), Vec::new(), Vec::new());
    for e in out {
        if omit.contains(&e.kind.as_str()) {
            continue;
        }
        let line = format!("{} {}", e.kind, e.data).into_bytes();
        // A child reports from its own turn, and a background command runs
        // beside the turn and the other commands.
        if e.kind == "child" {
            children.push(line);
        } else if e.kind.starts_with("proc_") {
            procs.push(line);
        } else {
            lines.push(line);
        }
    }
    procs.sort_by_cached_key(|l| PROC_ID.find(l).map(|m| m.as_bytes().to_vec()));
    lines.extend(procs);
    lines.extend(children);
    lines
}

/// Blanks the event number, the one "seq" at the top level of an event. Entry
/// numbers nested inside it stay.
fn blank_seq(data: &str) -> String {
    let b = data.as_bytes();
    let (mut depth, mut in_string, mut i) = (0, false, 0);
    while i < b.len() {
        match b[i] {
            b'\\' if in_string => i += 1,
            b'"' if in_string => in_string = false,
            _ if in_string => {}
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                if depth == 1 && b[i..].starts_with(br#""seq":"#) {
                    let from = i + 6;
                    let digits = b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
                    return format!("{}<n>{}", &data[..from], &data[from + digits..]);
                }
                in_string = true;
            }
            _ => {}
        }
        i += 1;
    }
    data.into()
}

/// Lists a folder as recorded paths and contents.
fn files(dir: &Path, label: &str, out: &mut Vec<(String, Bytes)>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        let name = format!("{label}/{file}");
        let Ok(info) = fs::symlink_metadata(&path) else {
            continue;
        };
        if info.is_dir() {
            if file == ".git" {
                out.push((format!("{name}/"), Vec::new()));
                continue;
            }
            if fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none()) {
                out.push((format!("{name}/"), b"(empty folder)".to_vec()));
            }
            files(&path, &name, out);
            continue;
        }
        // A write the shutdown cut short leaves its temporary file behind.
        if file.starts_with(".tmp-") {
            continue;
        }
        let mode = format!("({:04o}) ", info.permissions().mode() & 0o777);
        let body = if info.is_symlink() {
            let to = fs::read_link(&path).unwrap_or_default();
            format!("-> {}", to.display()).into_bytes()
        } else if !info.is_file() {
            b"(special)".to_vec()
        } else if matches!(file.as_str(), "token" | "url" | "lock") || file.ends_with(".lock") {
            format!("{mode}(present)").into_bytes()
        } else {
            let mut body = fs::read(&path).unwrap_or_default();
            if body.contains(&0) || body.len() > 200_000 {
                body = format!("({} bytes, sha256 {})", body.len(), sha256(&body)).into_bytes();
            }
            [mode.as_bytes(), &body].concat()
        };
        out.push((name, body));
    }
}

fn section(out: &mut Bytes, name: &str, lines: Vec<Bytes>) {
    if lines.is_empty() {
        return;
    }
    out.extend(format!("=== {name} ===\n").into_bytes());
    for line in lines {
        out.extend(line);
        out.push(b'\n');
    }
}

/// Everything the run is judged on.
pub fn transcript(run: &Run) -> Bytes {
    let sc = run.scenario;
    let (mut posts, gets, mut search, mut mcp, problems) = {
        let s = run.fake.state();
        let gets: Vec<Bytes> = s.gets.iter().cloned().collect();
        (
            s.posts.clone(),
            gets,
            s.search_log.clone(),
            s.mcp_log.clone(),
            s.problems.clone(),
        )
    };
    if let Some(m) = run.mutation {
        posts.iter_mut().for_each(|p| m.request(p));
    }
    if sc.sort_posts {
        sort_blind(&mut posts);
        sort_blind(&mut search);
        sort_blind(&mut mcp);
    }
    for p in problems {
        run.fail(p);
    }

    // The server runs in UTC, so its days are the only ones it can write.
    let mut pairs = vec![
        (run.var("self"), "<runner>"),
        (run.root.display().to_string(), "<root>"),
        (run.fake.url.replacen("http://", "", 1), "<model>"),
    ];
    if !run.listen.is_empty() {
        pairs.push((run.listen.clone(), "<server>"));
    }
    let mut n = Normaliser {
        pairs,
        ids: HashMap::new(),
        counts: HashMap::new(),
        used: BTreeSet::new(),
        hex: Vec::new(),
        today: vec![date(run.began), date(Time::now_utc())],
        began: run.began.unix(),
    };
    for id in session_order(&run.home) {
        n.id("sess", id.as_bytes());
    }
    let written = |n: &mut Normaliser, lines: Vec<Bytes>| -> Vec<Bytes> {
        lines.iter().map(|l| clip(n.apply(l))).collect()
    };

    let mut out = Vec::new();
    let log = run.log();
    let api = written(&mut n, log.api.clone());
    section(&mut out, "api", api);
    let posts = written(&mut n, posts);
    section(&mut out, "model requests", posts);
    let gets = written(&mut n, gets);
    section(&mut out, "model probes (set)", gets);
    let search = written(&mut n, search);
    section(&mut out, "search requests", search);
    let mcp = written(&mut n, mcp);
    section(&mut out, "mcp http requests", mcp);
    for (i, id) in log.order.iter().enumerate() {
        let events = log.events.get(id).map_or(&[][..], Vec::as_slice);
        let mut lines: Vec<Bytes> = merge(events, &sc.omit).iter().map(|l| n.apply(l)).collect();
        // Sorted after normalising, so that timings do not decide the order.
        if sc.sort_events {
            sort_blind(&mut lines);
        }
        // Events a second goroutine publishes may land anywhere among the rest.
        let (loose, mut lines): (Vec<Bytes>, Vec<Bytes>) = lines
            .into_iter()
            .partition(|l| sc.unplaced.iter().any(|k| kind(l) == k.as_bytes()));
        by_child(&mut lines);
        lines.extend(loose);
        let lines = lines.into_iter().map(clip).collect();
        section(&mut out, &format!("events of session {}", i + 1), lines);
    }
    // The list stream repeats a session's state as often as it is reached, at
    // moments that depend on timing, so it is recorded as a set.
    let global: BTreeSet<Bytes> = log.global.iter().map(|g| n.apply(g.as_bytes())).collect();
    section(
        &mut out,
        "session list events (set)",
        global.into_iter().map(clip).collect(),
    );
    drop(log);

    if !run.no_state {
        let mut all = Vec::new();
        files(&run.home, "home", &mut all);
        files(&run.project, "project", &mut all);
        if let Ok(log) = fs::read(run.root.join("mcp-stdio.log")) {
            all.push(("mcp-stdio.log".into(), log));
        }
        let mut all: Vec<(Bytes, Bytes)> = all
            .into_iter()
            .map(|(name, body)| (n.apply(name.as_bytes()), clip(n.apply(&body))))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        out.extend(b"=== files ===\n");
        for (name, body) in all {
            out.extend(b"--- ");
            out.extend(name);
            out.push(b'\n');
            out.extend(body.strip_suffix(b"\n").unwrap_or(&body));
            out.push(b'\n');
        }
    }

    n.used.insert("<n>");
    let used: BTreeMap<&str, &str> = n.used.iter().map(|m| (*m, reason(m))).collect();
    let mut used: Vec<String> = used.iter().map(|(k, why)| format!("{k}: {why}")).collect();
    used.sort();
    out.extend(format!("=== normalised ===\n{}\n", used.join("\n")).into_bytes());
    out
}
