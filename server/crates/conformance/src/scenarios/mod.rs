//! The scenarios, each a story driven through the HTTP API.

mod agents;
mod api;
mod life;
mod mcp;
mod perms;
mod plan;
mod protocols;
mod replay;
mod tools;
mod turn;

use crate::reply::Reply;
use crate::run::{Run, agent_config};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

type Step = Arc<dyn Fn(&mut Run) + Send + Sync>;

pub struct Scenario {
    pub name: String,
    pub protocol: &'static str,
    /// Edits the fake, the config and the folders before the server starts.
    pub setups: Vec<Step>,
    pub play: Step,
    /// Records generation requests as a sorted set, for turns that send several
    /// at once. `sort_events` does the same for events.
    pub sort_posts: bool,
    pub sort_events: bool,
    /// Event types whose count or order depends on timing.
    pub omit: Vec<&'static str>,
    /// Event types a second goroutine publishes, which may land anywhere among
    /// the rest. They are counted, and recorded last.
    pub unplaced: Vec<&'static str>,
    /// Skipped on a machine without git.
    pub needs_git: bool,
    /// Judged by what it checks itself, and has no recording.
    pub unrecorded: bool,
}

impl Scenario {
    fn new(name: impl Into<String>, play: impl Fn(&mut Run) + Send + Sync + 'static) -> Self {
        Scenario {
            name: name.into(),
            protocol: "llamacpp",
            setups: Vec::new(),
            play: Arc::new(play),
            sort_posts: false,
            sort_events: false,
            omit: Vec::new(),
            unplaced: Vec::new(),
            needs_git: false,
            unrecorded: false,
        }
    }

    fn setup(mut self, step: impl Fn(&mut Run) + Send + Sync + 'static) -> Self {
        self.setups.push(Arc::new(step));
        self
    }

    fn full(self) -> Self {
        self.setup(full)
    }

    fn protocol(mut self, protocol: &'static str) -> Self {
        self.protocol = protocol;
        self
    }

    fn sort_posts(mut self) -> Self {
        self.sort_posts = true;
        self
    }

    fn needs_git(mut self) -> Self {
        self.needs_git = true;
        self
    }
}

/// The folder that holds the recordings, tables and recorded replies.
pub fn data() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance"))
}

fn recorded(name: &str) -> String {
    let path = data().join("replies").join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("Read {}: {e}", path.display()))
}

pub fn all() -> Vec<Scenario> {
    [
        protocols::scenarios(),
        replay::scenarios(),
        turn::scenarios(),
        perms::scenarios(),
        plan::scenarios(),
        agents::scenarios(),
        tools::scenarios(),
        mcp::scenarios(),
        api::scenarios(),
        life::scenarios(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Runs every tool without asking.
fn full(r: &mut Run) {
    r.config["permissions"] = json!("full");
}

/// Adds config fields before the server starts.
fn set(fields: Value) -> impl Fn(&mut Run) + Send + Sync {
    move |r| merge(&mut r.config, &fields)
}

/// Changes fields of the first agent.
fn with_agent(fields: Value) -> impl Fn(&mut Run) + Send + Sync {
    move |r| merge(r.agent(), &fields)
}

fn merge(into: &mut Value, fields: &Value) {
    for (k, v) in fields.as_object().into_iter().flatten() {
        into[k] = v.clone();
    }
}

/// Adds a second agent the first may hand work to.
fn reviewer(r: &mut Run) {
    let url = r.fake.url.clone();
    let a = r.agent();
    a["name"] = json!("Alpha");
    a["calls"] = json!(["agt_bbbbbbbbbbbbbbbb"]);
    a["concurrency"] = json!(3);
    let protocol = a["protocol"].as_str().unwrap_or_default().to_owned();
    let mut b = agent_config("agt_bbbbbbbbbbbbbbbb", "Reviewer", &url, &protocol);
    b["description"] = json!("Reads code and reports");
    b["concurrency"] = json!(2);
    if let Some(agents) = r.config["agents"].as_array_mut() {
        agents.push(b);
    }
}

fn project_file(path: &'static str, content: &'static str) -> impl Fn(&mut Run) + Send + Sync {
    move |r| r.file(path, content)
}

/// A scenario of one message answered by the replies given.
fn turn(name: impl Into<String>, text: &'static str, replies: Vec<Reply>) -> Scenario {
    Scenario::new(name, move |r| {
        r.session();
        r.fake.queue(replies.clone());
        r.say(text);
    })
}

fn repeated(reply: Reply, n: usize) -> Vec<Reply> {
    vec![reply; n]
}

/// Numbered lines, from 1.
fn lines(n: usize, line: impl Fn(usize) -> String) -> String {
    (1..=n).map(|i| line(i) + "\n").collect()
}

fn search_on(r: &mut Run) {
    r.config["search"] = json!({"provider": "exa", "max_chars": 4000,
        "providers": [{"name": "exa", "url": r.fake.url, "key": "exa-fake"}]});
}

/// Waits for the nth permission asked for and answers it.
fn decide(r: &Run, n: usize, body: &str) {
    r.wait("permission", r#""type":"permission""#, n);
    r.call("POST", "/api/permissions/{perm}", body);
}
