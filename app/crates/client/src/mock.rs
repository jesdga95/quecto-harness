//! A harness driven by a scenario file, on a clock that moves only when told.

use crate::transport::{ConnEvent, Connection, Request, Response, Transport};
use crate::{ApiError, Client};
use anyhow::Context as _;
use futures::FutureExt;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub session: String,
    pub at_ms: u64,
    pub after_ms: u64,
    pub frame: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Route {
    pub status: Option<u16>,
    pub body: Option<Value>,
    pub file: Option<String>,
    pub content_type: Option<String>,
    pub delay_ms: u64,
    pub hang: bool,
    /// The request is acted on and its answer never arrives.
    pub lost: bool,
    pub emit: Vec<Frame>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Seed {
    pub routes: BTreeMap<String, Route>,
    pub feed: Option<Value>,
    pub events: BTreeMap<String, Vec<Frame>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub sidebar: Option<bool>,
    pub folded_projects: Vec<String>,
    pub expanded_projects: Vec<String>,
    pub reduced_motion: bool,
}

/// One scripted UI step. `name` is an element name.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Click(String),
    RightClick(String),
    DoubleClick(String),
    Hover(String),
    Type(String),
    Key(String),
    Scroll { name: String, to: ScrollTo },
    Wait(u64),
    Emit { session: String, frame: Value },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollTo {
    Top,
    End,
    Offset(f64),
}

impl Action {
    fn parse(v: &Value) -> Option<Action> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        if let Some(name) = text("scroll") {
            let to = match v.get("to")? {
                Value::String(s) if s == "top" => ScrollTo::Top,
                Value::String(s) if s == "end" => ScrollTo::End,
                other => ScrollTo::Offset(other.as_f64()?),
            };
            return Some(Action::Scroll { name, to });
        }
        if let Some(e) = v.get("emit") {
            return Some(Action::Emit {
                session: e.get("session")?.as_str()?.to_owned(),
                frame: e.get("frame")?.clone(),
            });
        }
        None.or_else(|| text("click").map(Action::Click))
            .or_else(|| text("right_click").map(Action::RightClick))
            .or_else(|| text("double_click").map(Action::DoubleClick))
            .or_else(|| text("hover").map(Action::Hover))
            .or_else(|| text("type").map(Action::Type))
            .or_else(|| text("key").map(Action::Key))
            .or_else(|| v.get("wait").and_then(Value::as_u64).map(Action::Wait))
    }
}

#[derive(Debug, Clone, Deserialize)]
struct File {
    name: String,
    #[serde(default)]
    seed: Seed,
    #[serde(default)]
    seeds: Vec<String>,
    clock: Option<String>,
    timezone: Option<String>,
    scheme: Option<String>,
    mode: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    scale: Option<f32>,
    #[serde(default)]
    prefs: Prefs,
    #[serde(default)]
    actions: Vec<Value>,
    hover: Option<String>,
    focus: Option<String>,
    press: Option<String>,
    animation_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: String,
    pub seed: Seed,
    /// The folder `file` routes are relative to.
    pub folder: PathBuf,
    /// Milliseconds since the epoch.
    pub clock_ms: i64,
    pub timezone: String,
    pub dark: bool,
    pub plan: bool,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub prefs: Prefs,
    pub actions: Vec<Action>,
    pub hover: Option<String>,
    pub focus: Option<String>,
    pub press: Option<String>,
    pub animation_ms: Option<u64>,
}

const DEFAULT_CLOCK: &str = "2026-12-24T12:00:00Z";

impl Scenario {
    /// Reads a scenario and the seeds it names, from the seeds folder beside it.
    pub fn load(path: &Path) -> anyhow::Result<Scenario> {
        let read = |p: &Path| std::fs::read(p).with_context(|| format!("Read {}", p.display()));
        let file: File = serde_json::from_slice(&read(path)?)
            .with_context(|| format!("Parse {}", path.display()))?;
        let folder = path.parent().unwrap_or(Path::new(".")).to_owned();
        let mut seed = Seed::default();
        for name in &file.seeds {
            let p = folder.join("seeds").join(format!("{name}.json"));
            let part: Seed = serde_json::from_slice(&read(&p)?)
                .with_context(|| format!("Parse {}", p.display()))?;
            seed.merge(part);
        }
        seed.merge(file.seed);
        let actions = file
            .actions
            .iter()
            .map(|a| {
                Action::parse(a)
                    .with_context(|| format!("Unknown action in {}: {a}", path.display()))
            })
            .collect::<anyhow::Result<_>>()?;
        let clock = protocol::Timestamp(file.clock.unwrap_or_else(|| DEFAULT_CLOCK.into()));
        Ok(Scenario {
            name: file.name,
            seed,
            folder,
            clock_ms: clock
                .millis()
                .with_context(|| format!("Not an RFC 3339 time: {}", clock.0))?,
            timezone: file.timezone.unwrap_or_else(|| "UTC".into()),
            dark: file.scheme.as_deref() == Some("dark"),
            plan: file.mode.as_deref() == Some("plan"),
            width: file.width.unwrap_or(1280),
            height: file.height.unwrap_or(800),
            scale: file.scale.unwrap_or(2.0),
            prefs: file.prefs,
            actions,
            hover: file.hover,
            focus: file.focus,
            press: file.press,
            animation_ms: file.animation_ms,
        })
    }
}

impl Seed {
    pub fn merge(&mut self, other: Seed) {
        self.routes.extend(other.routes);
        self.events.extend(other.events);
        if other.feed.is_some() {
            self.feed = other.feed;
        }
    }
}

enum Due {
    Frame { session: String, frame: Value },
    Wake(oneshot::Sender<()>),
    Reply(oneshot::Sender<Result<Response, ApiError>>, Response),
}

#[derive(Default)]
struct Inner {
    seed: Seed,
    folder: PathBuf,
    now: u64,
    due: Vec<(u64, u64, Due)>,
    order: u64,
    /// Open streams by session, the feed under "*".
    streams: HashMap<String, Vec<mpsc::UnboundedSender<ConnEvent>>>,
    seqs: HashMap<String, i64>,
    log: Vec<(String, String, Value)>,
    hung: Vec<oneshot::Sender<Result<Response, ApiError>>>,
    down: bool,
}

#[derive(Clone, Default)]
pub struct Mock {
    inner: Arc<Mutex<Inner>>,
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| {
                s.get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
            })
            .flatten();
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn split(path: &str) -> (String, BTreeMap<String, String>) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let params = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect();
    (decode(path), params)
}

impl Inner {
    fn route(&self, method: &str, path: &str) -> Option<Route> {
        let (path, params) = split(path);
        self.seed
            .routes
            .iter()
            .filter_map(|(key, route)| {
                let (m, rest) = key.split_once(' ')?;
                let (p, q) = rest.split_once('?').unwrap_or((rest, ""));
                let wanted: Vec<_> = q
                    .split('&')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.split_once('=').unwrap_or((s, "")))
                    .collect();
                let hit = m == method
                    && p == path
                    && wanted
                        .iter()
                        .all(|(k, v)| params.get(*k).is_some_and(|have| have == v));
                hit.then_some((wanted.len(), route))
            })
            .max_by_key(|(n, _)| *n)
            .map(|(_, r)| r.clone())
    }

    fn schedule(&mut self, after: u64, what: Due) {
        self.order += 1;
        self.due.push((self.now + after, self.order, what));
    }

    fn next_seq(&mut self, session: &str) -> i64 {
        let seed = &self.seed;
        let seq = self.seqs.entry(session.to_owned()).or_insert_with(|| {
            let snapshot = seed.routes.get(&format!("GET /api/sessions/{session}"));
            snapshot
                .and_then(|r| r.body.as_ref()?.get("last_seq")?.as_i64())
                .unwrap_or(0)
        });
        *seq += 1;
        *seq
    }

    fn deliver(&mut self, session: &str, mut frame: Value) {
        let kind = frame
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let name = if session == "*" {
            "state".to_owned()
        } else {
            kind
        };
        if session != "*" && frame.get("seq").is_none() {
            let seq = self.next_seq(session);
            if let Some(o) = frame.as_object_mut() {
                o.insert("seq".into(), seq.into());
            }
        }
        if session == "*"
            && let Some(o) = frame.as_object_mut()
        {
            o.remove("type");
        }
        let data = frame.to_string();
        if let Some(list) = self.streams.get_mut(session) {
            list.retain(|tx| {
                tx.unbounded_send(ConnEvent::Message {
                    name: name.clone(),
                    data: data.clone(),
                })
                .is_ok()
            });
        }
    }

    /// Delivers everything due by now, in time order.
    fn run(&mut self) {
        loop {
            let next = self
                .due
                .iter()
                .enumerate()
                .filter(|(_, d)| d.0 <= self.now)
                .min_by_key(|(_, d)| (d.0, d.1))
                .map(|(i, _)| i);
            let Some(i) = next else { break };
            match self.due.remove(i).2 {
                Due::Frame { session, frame } => self.deliver(&session, frame),
                Due::Wake(tx) => {
                    let _ = tx.send(());
                }
                Due::Reply(tx, response) => {
                    let _ = tx.send(Ok(response));
                }
            }
        }
    }
}

impl Mock {
    pub fn new(seed: Seed, folder: PathBuf) -> Mock {
        let mock = Mock::default();
        {
            let mut inner = mock.lock();
            inner.seed = seed;
            inner.folder = folder;
        }
        mock
    }

    /// The mock of a scenario and a client on it. Freezes the clock at its instant.
    pub fn open(scenario: &Scenario) -> (Mock, Client) {
        crate::clock::freeze(Some(scenario.clock_ms));
        crate::transcript::reset_ids();
        let mock = Mock::new(scenario.seed.clone(), scenario.folder.clone());
        let client = mock.client();
        (mock, client)
    }

    pub fn client(&self) -> Client {
        Client::new(Arc::new(self.clone()))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Moves the clock and delivers what fell due.
    pub fn advance(&self, ms: u64) {
        let mut inner = self.lock();
        let end = inner.now + ms;
        // Step through each instant, so a frame that schedules nothing later
        // than the end is still delivered in order.
        while let Some(at) = inner.due.iter().map(|d| d.0).filter(|at| *at <= end).min() {
            inner.now = inner.now.max(at);
            inner.run();
        }
        inner.now = end;
        drop(inner);
        crate::clock::advance(ms as i64);
    }

    /// Delivers one frame now.
    pub fn emit(&self, session: &str, frame: Value) {
        self.lock().deliver(session, frame);
    }

    /// Ends every open stream, and refuses requests while down.
    pub fn set_down(&self, down: bool) {
        let mut inner = self.lock();
        inner.down = down;
        if down {
            for (_, list) in inner.streams.drain() {
                for tx in list {
                    let _ = tx.unbounded_send(ConnEvent::Closed(None));
                }
            }
        }
    }

    pub fn set_route(&self, key: &str, route: Route) {
        self.lock().seed.routes.insert(key.to_owned(), route);
    }

    /// Every request so far: method, path and body.
    pub fn requests(&self) -> Vec<(String, String, Value)> {
        self.lock().log.clone()
    }
}

fn ready(response: Result<Response, ApiError>) -> BoxFuture<'static, Result<Response, ApiError>> {
    futures::future::ready(response).boxed()
}

fn json_response(status: u16, body: &Value) -> Response {
    Response {
        status,
        content_type: "application/json".into(),
        body: body.to_string().into_bytes(),
    }
}

impl Transport for Mock {
    fn request(&self, request: Request) -> BoxFuture<'static, Result<Response, ApiError>> {
        let mut inner = self.lock();
        let body = request
            .body
            .as_deref()
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or(Value::Null);
        inner
            .log
            .push((request.method.to_owned(), request.path.clone(), body));
        if inner.down {
            return ready(Err(ApiError::unsent()));
        }
        let Some(route) = inner.route(request.method, &request.path) else {
            return ready(Ok(if request.method == "GET" {
                json_response(404, &json!({"error": "No such endpoint: check the path"}))
            } else {
                json_response(200, &json!({}))
            }));
        };
        if route.hang {
            let (tx, rx) = oneshot::channel();
            inner.hung.push(tx);
            return async move { rx.await.unwrap_or_else(|_| Err(ApiError::unreachable())) }
                .boxed();
        }
        let status = route.status.unwrap_or(200);
        let response = match (&route.file, &route.body) {
            (Some(file), _) => match std::fs::read(inner.folder.join(file)) {
                Ok(bytes) => Response {
                    status,
                    content_type: route.content_type.clone().unwrap_or_default(),
                    body: bytes,
                },
                Err(_) => json_response(
                    404,
                    &json!({"error": format!("The scenario has no file {file}")}),
                ),
            },
            (None, Some(body)) => json_response(status, body),
            (None, None) => Response {
                status,
                ..Default::default()
            },
        };
        for f in route.emit {
            let after = route.delay_ms + f.after_ms;
            inner.schedule(
                after,
                Due::Frame {
                    session: f.session,
                    frame: f.frame,
                },
            );
        }
        let lost = route.lost;
        if route.delay_ms > 0 {
            let (tx, rx) = oneshot::channel();
            inner.schedule(route.delay_ms, Due::Reply(tx, response));
            return async move {
                let got = rx.await.unwrap_or_else(|_| Err(ApiError::unreachable()));
                if lost {
                    Err(ApiError::unreachable())
                } else {
                    got
                }
            }
            .boxed();
        }
        if lost {
            return ready(Err(ApiError::unreachable()));
        }
        // Frames due at once wait for the next advance, so the answer is read first.
        ready(Ok(response))
    }

    fn connect(&self, path: String) -> Connection {
        let (tx, events) = mpsc::unbounded();
        let mut inner = self.lock();
        if inner.down {
            let _ = tx.unbounded_send(ConnEvent::Closed(None));
            return Connection {
                events,
                guard: Box::new(()),
            };
        }
        let (route, params) = split(&path);
        let _ = tx.unbounded_send(ConnEvent::Open);
        if route == "/api/events/sessions" {
            let feed = inner
                .seed
                .feed
                .clone()
                .unwrap_or_else(|| json!({"states": {}, "running": {}}));
            let _ = tx.unbounded_send(ConnEvent::Message {
                name: "states".into(),
                data: feed.to_string(),
            });
            inner.streams.entry("*".into()).or_default().push(tx);
        } else {
            let session = params.get("session").cloned().unwrap_or_default();
            let from: i64 = params.get("from").and_then(|f| f.parse().ok()).unwrap_or(0);
            inner.streams.entry(session.clone()).or_default().push(tx);
            let frames = inner.seed.events.get(&session).cloned().unwrap_or_default();
            for f in frames {
                if f.frame
                    .get("seq")
                    .and_then(Value::as_i64)
                    .is_some_and(|s| s <= from)
                {
                    continue;
                }
                inner.schedule(
                    f.at_ms,
                    Due::Frame {
                        session: session.clone(),
                        frame: f.frame,
                    },
                );
            }
            inner.run();
        }
        Connection {
            events,
            guard: Box::new(()),
        }
    }

    fn sleep(&self, time: Duration) -> BoxFuture<'static, ()> {
        let (tx, rx) = oneshot::channel();
        self.lock().schedule(time.as_millis() as u64, Due::Wake(tx));
        async move {
            let _ = rx.await;
        }
        .boxed()
    }
}
