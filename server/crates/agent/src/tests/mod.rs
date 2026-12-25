//! The engine driven against a scripted model server.

mod replay;

mod agent;
mod ask;
mod compaction;
mod delegate;
mod features;
mod mcp;
mod media;
mod memory;
mod plan;
mod procs;
mod resend;
mod risks;
mod routine;
mod steering;
mod stops;
mod usage;

pub(crate) use replay::Replay;

use crate::brief::Brief;
use crate::session::{Inner, Session};
use crate::{Backends, Clients, Engine, Services, TurnState, permission_event};
use config::{Agent, Config, Paths};
use engine_api::{Engine as _, Event, Publisher, Question};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use store::Entry;
use tokio_util::sync::CancellationToken;

pub(crate) fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The events a page would have been sent.
#[derive(Default)]
pub(crate) struct Recorder {
    events: Mutex<Vec<(String, Event)>>,
}

impl Publisher for Recorder {
    fn publish(&self, session: &str, event: Event) {
        locked(&self.events).push((session.to_owned(), event));
    }

    fn mark(&self, _: &str) -> i64 {
        locked(&self.events).len() as i64
    }

    fn drop_session(&self, _: &str) {}
}

impl Recorder {
    pub fn all(&self) -> Vec<(String, Event)> {
        locked(&self.events).clone()
    }

    pub fn of_type(&self, kind: &str) -> Vec<Event> {
        let events = locked(&self.events);
        let found = events.iter().filter(|(_, e)| e.kind == kind);
        found.map(|(_, e)| e.clone()).collect()
    }

    pub fn states(&self) -> Vec<String> {
        let all = self.of_type("status");
        all.iter().map(|e| text(e, "state")).collect()
    }
}

/// One field of an event, null where it has none.
pub(crate) fn field(e: &Event, name: &str) -> Value {
    e.value(name).unwrap_or_default()
}

pub(crate) fn text(e: &Event, name: &str) -> String {
    field(e, name).as_str().unwrap_or_default().to_owned()
}

/// A folder removed with everything in it when dropped.
pub(crate) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("qh-agent-{}-{n}-{now}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        TempDir(dir.canonicalize().expect("a real path"))
    }

    pub fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) struct Harness {
    pub engine: Arc<Engine>,
    pub cfg: Arc<config::Store>,
    pub store: Arc<store::Sessions>,
    pub files: Arc<store::Files>,
    pub broker: Arc<perms::Broker>,
    pub rec: Arc<Recorder>,
    pub replay: Arc<Replay>,
    pub paths: Paths,
    pub project: String,
    pub url: String,
    pub agent: Mutex<Agent>,
    pub shutdown: CancellationToken,
    pub home: TempDir,
    pub rt: tokio::runtime::Runtime,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.shutdown.cancel();
        self.broker.cancel_all();
        self.engine.wait(Duration::from_secs(5));
    }
}

impl Harness {
    pub fn new(fixtures: &[&str]) -> Harness {
        let pool = Arc::new(Clients(Arc::new(llm::Pool::new())));
        Harness::build(TempDir::new(), fixtures, pool)
    }

    /// A server over the state in a folder, which may hold sessions already.
    pub fn build(home: TempDir, fixtures: &[&str], backends: Arc<dyn Backends>) -> Harness {
        let paths = Paths::at(&home.path("state"));
        paths.ensure_dirs().expect("state folders");
        let cfg = Arc::new(config::Store::open(paths.clone()).expect("a config"));
        let project = home.path("project");
        std::fs::create_dir_all(&project).expect("a project");
        std::fs::write(format!("{project}/file.txt"), "one\ntwo\n").expect("a file");
        if !cfg.config().projects.contains(&project) {
            cfg.add_project(&project).expect("a listed project");
        }

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let replay = Replay::new(fixtures);
        let url = rt.block_on(replay.clone().serve());

        let store = Arc::new(store::Sessions::open(&paths.sessions).expect("sessions"));
        let files = Arc::new(store::Files::open(&paths.files).expect("files"));
        let rec = Arc::new(Recorder::default());
        let emit = rec.clone();
        let broker = Arc::new(perms::Broker::new(cfg.clone(), move |sid, r| {
            emit.publish(sid, permission_event(r));
        }));
        let shutdown = CancellationToken::new();
        let engine = Engine::new(Services {
            shutdown: shutdown.clone(),
            handle: rt.handle().clone(),
            config: cfg.clone(),
            sessions: store.clone(),
            files: files.clone(),
            backends,
            searches: Arc::new(search::Providers::new()),
            broker: broker.clone(),
            publisher: rec.clone(),
        });
        engine.set_retry(vec![Duration::from_millis(1); 2]);

        let h = Harness {
            engine,
            cfg,
            store,
            files,
            broker,
            rec,
            replay,
            paths,
            project,
            url,
            agent: Mutex::default(),
            shutdown,
            home,
            rt,
        };
        // State that was served before holds the agent its sessions name.
        let held = h
            .cfg
            .config()
            .agents
            .into_iter()
            .find(|a| a.name == "Local");
        let agent = match held {
            Some(a) => {
                let edited = h.cfg.update_agent(&a.id, |a| a.url.clone_from(&h.url));
                edited.expect("pointed here").1
            }
            None => h.add_agent("Local", &h.url, "Alpha-12B"),
        };
        h.cfg.select_agent(&agent.id).expect("selected");
        *locked(&h.agent) = agent;
        h
    }

    /// Stores an agent without selecting it.
    pub fn add_agent(&self, name: &str, url: &str, model: &str) -> Agent {
        let agent = Agent {
            name: name.into(),
            url: url.into(),
            model: model.into(),
            ..Agent::default()
        };
        self.cfg.add_agent(agent).expect("an agent").1
    }

    pub fn agent(&self) -> Agent {
        locked(&self.agent).clone()
    }

    /// Edits the harness's own agent and moves live sessions onto the result.
    pub fn set_agent(&self, change: impl FnOnce(&mut Agent)) -> Agent {
        let id = self.agent().id;
        let (_, agent) = self.cfg.update_agent(&id, change).expect("an edit");
        *locked(&self.agent) = agent.clone();
        self.engine.set_agent();
        agent
    }

    pub fn configure(&self, change: impl FnOnce(&mut Config)) {
        self.cfg.update(change).expect("a change");
    }

    pub fn session(&self) -> Arc<Session> {
        self.session_with("Alpha-12B")
    }

    pub fn session_with(&self, model: &str) -> Arc<Session> {
        self.set_agent(|a| a.model = model.into());
        let (doc, _) = self.engine.create(&self.project).expect("a session");
        self.engine.session(&doc.id).expect("held")
    }

    pub fn send(&self, s: &Session, text: &str) -> crate::Sent {
        self.engine.send(&s.id, text, &[]).expect("sent")
    }

    pub fn stop(&self, s: &Session) -> TurnState {
        self.engine.stop(&s.id).expect("stopped")
    }

    /// Sends a message and waits for the turn it starts to end.
    pub fn turn(&self, s: &Session, text: &str) {
        self.send(s, text);
        wait_idle(s);
    }

    pub fn wait_requests(&self, n: usize) {
        until(&format!("{n} requests"), || self.replay.count() >= n);
    }

    pub fn wait_card(&self, s: &Session) -> String {
        until("a permission card", || {
            !self.broker.pending(&s.id).is_empty()
        });
        self.broker.pending(&s.id)[0].id.clone()
    }

    pub fn wait_question(&self, s: &Session) -> Question {
        until("a question", || {
            self.engine.pending_question(&s.id).is_some()
        });
        self.engine.pending_question(&s.id).expect("still open")
    }

    pub fn decide(&self, id: &str, decision: perms::Decision) {
        self.broker.resolve(id, decision).expect("an open card");
    }

    pub fn allow(&self, prefix: &str) {
        self.configure(|c| c.mode = config::Mode::Allowlist);
        self.cfg.add_allow(&self.project, prefix).expect("a rule");
    }

    /// Waits for every turn thread to end, so each event has been published.
    pub fn settle(&self) {
        self.engine.wait(Duration::from_secs(20));
    }

    /// Forgets the live session, as a restart does, leaving the file.
    pub fn forget_live(&self, id: &str) {
        self.engine.release(id);
    }
}

pub(crate) fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("still waiting for {what}");
}

pub(crate) fn wait_state(s: &Session, want: TurnState) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if s.state() == want {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("session is {:?}, want {want:?}", s.state());
}

pub(crate) fn wait_idle(s: &Session) {
    wait_state(s, TurnState::Idle);
}

pub(crate) fn entries(s: &Session) -> Vec<Entry> {
    s.lock().doc.entries.0.clone()
}

pub(crate) fn of_kind(s: &Session, kind: &str) -> Vec<Entry> {
    entries(s).into_iter().filter(|e| e.kind == kind).collect()
}

/// Appends an entry as given, in context and visible.
pub(crate) fn seed(s: &Session, kind: &str, content: &str) -> i64 {
    let mut inner = s.lock();
    let at = inner.append(entry(kind, content));
    inner.doc.entries.0[at].seq
}

pub(crate) fn entry(kind: &str, content: &str) -> Entry {
    let role = if kind == "compaction" { "user" } else { kind };
    Entry {
        kind: kind.into(),
        role: role.into(),
        content: content.into(),
        in_context: true,
        visible: true,
        ..Entry::default()
    }
}

pub(crate) fn top_brief() -> Brief {
    Brief {
        offer: tools::Offer {
            mode: config::WorkMode::Execute,
            ask: true,
            message: true,
            schedule: true,
            ..tools::Offer::default()
        },
        ..Brief::default()
    }
}

/// The prompt a session would send, without running a turn.
pub(crate) fn prompt(inner: &Inner, agent: &Agent) -> Vec<llm::Message> {
    let end = inner.doc.entries.0.len();
    inner.context_messages(agent, "", &top_brief(), &Default::default(), end)
}

/// The messages of one recorded request.
pub(crate) fn messages(body: &Value) -> Vec<Value> {
    body["messages"].as_array().cloned().unwrap_or_default()
}

pub(crate) fn content(message: &Value) -> String {
    message["content"].as_str().unwrap_or_default().to_owned()
}

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/testdata/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}
