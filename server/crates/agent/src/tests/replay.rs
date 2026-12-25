//! A model server that answers from recorded streams and keeps what it was
//! asked.

use super::{fixture, locked};
use gohttp::testing::{Seen, read_request};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// A script ending here keeps the connection open until the client leaves.
const HOLD: &str = "data: [HOLD]";
const CUT: &str = "data: [CUT]";
const TITLE: &str = "Give the task quoted below a title.";

#[derive(Default)]
pub(crate) struct State {
    scripts: VecDeque<Vec<String>>,
    by_model: HashMap<String, VecDeque<Vec<String>>>,
    held: HashMap<String, watch::Receiver<bool>>,
    pub delay: Duration,
    pub props_delay: Duration,
    pub status: Option<u16>,
    /// Refuses a request carrying a picture.
    pub no_vision: bool,
    /// The chat requests, counted from zero, answered 429.
    pub busy: Vec<usize>,
    /// The "basalt" key of every /props answer.
    pub basalt: Option<Value>,
    /// The message a request carrying a document is refused with.
    pub refuse_files: String,
    /// The longest request taken, in bytes. Zero takes any.
    pub window: usize,
    pub requests: Vec<Value>,
    /// Each chat request as it arrived.
    pub raw: Vec<Seen>,
    pub titles: Vec<Value>,
    pub queries: Vec<String>,
    pub loads: Vec<String>,
    pub order: Vec<&'static str>,
    pub answered: Vec<String>,
    /// How many scripts have reached their hold.
    pub paused: usize,
    /// How many held connections the client has closed.
    pub dropped: usize,
}

pub(crate) struct Replay {
    pub state: Mutex<State>,
}

pub(crate) fn frames(name: &str) -> VecDeque<String> {
    let raw = String::from_utf8(fixture(name)).expect("a text fixture");
    let blocks = raw.trim_end_matches('\n').split("\n\n");
    blocks
        .filter(|b| !b.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

fn script(name: &str) -> Vec<String> {
    frames(name).into()
}

/// Lets the held requests of one model go.
pub(crate) struct Gate(watch::Sender<bool>);

impl Gate {
    pub fn release(&self) {
        let _ = self.0.send(true);
    }
}

fn parts_of(body: &Value) -> impl Iterator<Item = &Value> {
    let messages = body["messages"].as_array().into_iter().flatten();
    messages.flat_map(|m| m["content"].as_array().into_iter().flatten())
}

pub(crate) fn carries(body: &Value, kind: &str) -> bool {
    parts_of(body).any(|p| p["type"] == kind)
}

impl Replay {
    pub fn new(fixtures: &[&str]) -> Arc<Replay> {
        let state = State {
            scripts: fixtures.iter().map(|f| script(f)).collect(),
            ..State::default()
        };
        Arc::new(Replay {
            state: Mutex::new(state),
        })
    }

    pub fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut locked(&self.state));
    }

    /// Scripts answered only to a request naming this model.
    pub fn for_model(&self, model: &str, fixtures: &[&str]) {
        let mut state = locked(&self.state);
        let queue = state.by_model.entry(model.into()).or_default();
        queue.extend(fixtures.iter().map(|f| script(f)));
    }

    /// Puts a recorded script ahead of the queued ones.
    pub fn push_front(&self, name: &str) {
        locked(&self.state).scripts.push_front(script(name));
    }

    /// Ends the next script after `keep` frames, by closing the connection or
    /// by falling silent on it.
    pub fn break_off(&self, keep: usize, silent: bool) {
        let mut state = locked(&self.state);
        let script = state.scripts.front_mut().expect("a script");
        script.truncate(keep);
        script.push(if silent { HOLD } else { CUT }.to_owned());
    }

    /// Rewrites the frames of the next script.
    pub fn rewrite(&self, from: &str, to: &str) {
        let mut state = locked(&self.state);
        for frame in state.scripts.front_mut().expect("a script") {
            *frame = frame.replace(from, to);
        }
    }

    pub fn hold(&self, model: &str) -> Gate {
        let (send, receive) = watch::channel(false);
        locked(&self.state).held.insert(model.into(), receive);
        Gate(send)
    }

    pub fn count(&self) -> usize {
        locked(&self.state).requests.len()
    }

    pub fn body(&self, i: usize) -> Value {
        let state = locked(&self.state);
        let held = state.requests.len();
        let body = state.requests.get(i).cloned();
        body.unwrap_or_else(|| panic!("no request {i}, {held} were made"))
    }

    pub fn last_body(&self) -> Value {
        self.body(self.count().saturating_sub(1))
    }

    pub fn bodies(&self) -> Vec<Value> {
        locked(&self.state).requests.clone()
    }

    pub fn order(&self) -> Vec<&'static str> {
        locked(&self.state).order.clone()
    }

    pub fn paused(&self) -> usize {
        locked(&self.state).paused
    }

    pub async fn serve(self: Arc<Self>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let addr = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            while let Ok((conn, _)) = listener.accept().await {
                tokio::spawn(self.clone().connection(conn));
            }
        });
        format!("http://{addr}")
    }

    async fn connection(self: Arc<Self>, conn: TcpStream) {
        let _ = conn.set_nodelay(true);
        let mut conn = BufReader::new(conn);
        while let Some(req) = read_request(&mut conn).await {
            if self.answer(&mut conn, req).await.is_none() {
                return;
            }
        }
    }

    /// Writes one answer. None ends the connection.
    async fn answer(&self, conn: &mut BufReader<TcpStream>, req: Seen) -> Option<()> {
        match req.path() {
            "/props" => self.props(conn, &req).await,
            "/v1/models" => json_reply(conn, 200, &fixture("v1-models.json")).await,
            "/v1/chat/completions" => self.chat(conn, req).await,
            "/v1/answer_now" => {
                let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                let id = body["request_id"].as_str().unwrap_or_default().to_owned();
                let reply = json!({"object": "answer_now", "request_id": id, "state": "thinking"});
                locked(&self.state).answered.push(id);
                json_reply(conn, 200, reply.to_string().as_bytes()).await
            }
            _ => json_reply(conn, 404, b"404 page not found").await,
        }
    }

    async fn props(&self, conn: &mut BufReader<TcpStream>, req: &Seen) -> Option<()> {
        let wait = locked(&self.state).props_delay;
        tokio::time::sleep(wait).await;
        let model = req.query("model").replace("%20", " ").replace('+', " ");
        let name = if model.is_empty() {
            "props-router.json"
        } else {
            let query = req.target.split_once('?').map_or("", |(_, q)| q);
            let refused = {
                let mut state = locked(&self.state);
                state.queries.push(query.to_owned());
                match req.query("autoload") {
                    "false" => false,
                    "true" => {
                        state.loads.push(model.clone());
                        false
                    }
                    _ => true,
                }
            };
            if refused {
                return json_reply(conn, 500, b"model-scoped GET without autoload").await;
            }
            if model == "Delta3.8-27B Q5" {
                "props-reasoning.json"
            } else {
                "props-model.json"
            }
        };
        let mut body = fixture(name);
        if let Some(basalt) = locked(&self.state).basalt.clone() {
            let mut value: Value = serde_json::from_slice(&body).expect("a props fixture");
            value["basalt"] = basalt;
            body = value.to_string().into_bytes();
        }
        json_reply(conn, 200, &body).await
    }

    async fn chat(&self, conn: &mut BufReader<TcpStream>, req: Seen) -> Option<()> {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last());
        let title = last
            .and_then(|m| m["content"].as_str())
            .is_some_and(|c| c.starts_with(TITLE));
        if title {
            {
                let mut state = locked(&self.state);
                state.titles.push(body);
                state.order.push("title");
            }
            return self.stream(conn, script("stream_title.txt")).await;
        }
        let model = body["model"].as_str().unwrap_or_default().to_owned();
        let gate = locked(&self.state).held.get(&model).cloned();
        if let Some(mut gate) = gate {
            let _ = gate.wait_for(|open| *open).await;
        }
        let (refusal, script) = {
            let mut state = locked(&self.state);
            let over = state.window > 0 && req.body.len() > state.window;
            state.requests.push(body.clone());
            state.raw.push(req);
            state.order.push("chat");
            let n = state.requests.len() - 1;
            let error =
                |status, message: &str| Some((status, json!({"error": {"message": message}})));
            if over {
                let refusal = json!({"error": {"type": "exceed_context_size_error"}});
                (Some((400, refusal)), None)
            } else if !state.refuse_files.is_empty() && carries(&body, "file") {
                (error(400, &state.refuse_files), None)
            } else if state.busy.contains(&n) {
                (error(429, "rate limited"), None)
            } else if state.no_vision && carries(&body, "image_url") {
                (error(400, "Vision is disabled for this server"), None)
            } else {
                let own = state.by_model.get_mut(&model).and_then(VecDeque::pop_front);
                let script = own.or_else(|| state.scripts.pop_front());
                match (state.status, &script) {
                    (Some(status), _) => (error(status, "replay refused the request"), None),
                    (None, None) => (
                        error(500, "the replay server ran out of scripted responses"),
                        None,
                    ),
                    _ => (None, script),
                }
            }
        };
        if let Some((status, body)) = refusal {
            return json_reply(conn, status, body.to_string().as_bytes()).await;
        }
        self.stream(conn, script.unwrap_or_default()).await
    }

    async fn stream(&self, conn: &mut BufReader<TcpStream>, script: Vec<String>) -> Option<()> {
        let delay = locked(&self.state).delay;
        let head = "HTTP/1.1 200 \r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
        conn.write_all(head.as_bytes()).await.ok()?;
        conn.flush().await.ok()?;
        for frame in script {
            if frame == CUT {
                return None;
            }
            if frame == HOLD {
                locked(&self.state).paused += 1;
                let mut rest = [0u8; 64];
                while conn.read(&mut rest).await.is_ok_and(|n| n > 0) {}
                locked(&self.state).dropped += 1;
                return None;
            }
            let data = format!("{frame}\n\n");
            let chunk = format!("{:x}\r\n{data}\r\n", data.len());
            conn.write_all(chunk.as_bytes()).await.ok()?;
            conn.flush().await.ok()?;
            tokio::time::sleep(delay).await;
        }
        conn.write_all(b"0\r\n\r\n").await.ok()?;
        conn.flush().await.ok()
    }
}

async fn json_reply(conn: &mut BufReader<TcpStream>, status: u16, body: &[u8]) -> Option<()> {
    let head = format!(
        "HTTP/1.1 {status} \r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    conn.write_all(head.as_bytes()).await.ok()?;
    conn.write_all(body).await.ok()?;
    conn.flush().await.ok()
}
