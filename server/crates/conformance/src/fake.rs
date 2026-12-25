//! The scripted model server, search provider and HTTP MCP server.

use crate::mcp;
use crate::reply::{Reply, text};
use gohttp::testing::{Seen, read_request};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

/// What the fake is told to say and what it has been asked.
#[derive(Default)]
pub struct State {
    pub replies: Vec<Reply>,
    pub posts: Vec<Vec<u8>>,
    pub gets: BTreeSet<Vec<u8>>,
    pub search_log: Vec<Vec<u8>>,
    pub mcp_log: Vec<Vec<u8>>,
    pub problems: Vec<String>,
    pub props: String,
    pub models: String,
    pub title: String,
    /// Answers to searches in order, each a status, a space and a body.
    pub search: Vec<String>,
    /// Answers a model-scoped GET with this status and body when set.
    pub probe: Option<(u16, String)>,
    /// Answer MCP requests over HTTP as event streams rather than JSON.
    pub mcp_stream: bool,
    /// Replaces the MCP protocol version offered back.
    pub mcp_version: String,
    pub last: Option<Instant>,
    searched: usize,
    calls: usize,
}

struct Shared {
    protocol: String,
    state: Mutex<State>,
    gates: Mutex<HashMap<String, CancellationToken>>,
    closed: CancellationToken,
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    shared: Arc<Shared>,
}

const RESULTS: &str = r#"{"results":[{"title":"One","url":"https://example.test/one","highlights":["First excerpt","Second excerpt"],"publishedDate":"2025-01-02"},{"url":"https://example.test/two","text":"Body of two"},{"title":"No address"}]}"#;

const ANTHROPIC_MODEL: &str = r#"{"type":"model","id":"test-model","display_name":"Test","max_input_tokens":32768,"max_tokens":4096,"capabilities":{"image_input":{"supported":true},"effort":{"supported":true,"low":{"supported":true},"medium":{"supported":true},"high":{"supported":true}}}}"#;

impl Fake {
    pub fn start(rt: &Handle, protocol: &str) -> std::io::Result<Fake> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let shared = Arc::new(Shared {
            protocol: protocol.into(),
            state: Mutex::new(State {
                title: "Scripted title".into(),
                ..State::default()
            }),
            gates: Mutex::default(),
            closed: CancellationToken::new(),
        });
        let serving = shared.clone();
        rt.spawn(async move {
            let Ok(listener) = TcpListener::from_std(listener) else {
                return;
            };
            loop {
                let accepted = tokio::select! {
                    a = listener.accept() => a,
                    () = serving.closed.cancelled() => return,
                };
                let Ok((conn, _)) = accepted else { return };
                let shared = serving.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = shared.serve(conn) => {}
                        () = shared.closed.cancelled() => {}
                    }
                });
            }
        });
        Ok(Fake { url, shared })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state()
    }

    pub fn queue(&self, replies: impl IntoIterator<Item = Reply>) {
        self.state().replies.extend(replies);
    }

    /// Opens a gate. Opening it twice is harmless.
    pub fn release(&self, name: &str) {
        self.shared.gate(name).cancel();
    }

    pub fn close(&self) {
        self.shared.closed.cancel();
    }
}

/// One request as recorded: method, target, the headers a server chooses, and
/// the body bytes untouched.
fn line(req: &Seen, with_body: bool) -> Vec<u8> {
    let mut headers: Vec<(String, Vec<&str>)> = Vec::new();
    for (name, value) in &req.headers {
        let name = canonical(name);
        let own = [
            "Host",
            "Content-Length",
            "Accept-Encoding",
            "User-Agent",
            "Connection",
        ];
        if own.contains(&name.as_str()) {
            continue;
        }
        match headers.iter_mut().find(|(n, _)| *n == name) {
            Some((_, values)) => values.push(value),
            None => headers.push((name, vec![value])),
        }
    }
    let mut shown: Vec<String> = headers
        .iter()
        .map(|(n, v)| format!("{n}: {}", v.join(", ")))
        .collect();
    shown.sort();
    let mut out = format!("{} {} [{}]", req.method, req.target, shown.join("; ")).into_bytes();
    if with_body && !req.body.is_empty() {
        out.push(b'\n');
        out.extend(&req.body);
    }
    out
}

/// A header name with each word capitalised.
fn canonical(name: &str) -> String {
    let word = |w: &str| {
        let mut w = w.to_ascii_lowercase();
        if let Some(first) = w.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        w
    };
    name.split('-').map(word).collect::<Vec<_>>().join("-")
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// Whether a body has every part of a match, which NUL separates.
fn holds(body: &[u8], match_text: &str) -> bool {
    match_text.split('\0').all(|p| contains(body, p.as_bytes()))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// How one request is to be answered.
enum Answer {
    /// Status, headers and a body of known length.
    Plain(u16, Vec<(String, String)>, String),
    Scripted(Box<Reply>),
}

fn json(status: u16, body: impl Into<String>) -> Answer {
    let kind = ("Content-Type".into(), "application/json".into());
    Answer::Plain(status, vec![kind], body.into())
}

fn head(status: u16, headers: &[(String, String)]) -> String {
    let mut reason = reason(status).to_owned();
    if reason.is_empty() {
        reason = format!("status code {status}");
    }
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        out += &format!("{name}: {value}\r\n");
    }
    out
}

async fn plain(
    conn: &mut BufReader<TcpStream>,
    status: u16,
    headers: &[(String, String)],
    body: &str,
) -> std::io::Result<()> {
    let head = head(status, headers);
    let out = format!("{head}Content-Length: {}\r\n\r\n{body}", body.len());
    conn.write_all(out.as_bytes()).await?;
    conn.flush().await
}

/// Waits until the client leaves.
async fn gone(conn: &mut BufReader<TcpStream>) {
    loop {
        match conn.fill_buf().await {
            Ok([]) | Err(_) => return,
            // A request sent ahead of this reply is left to be read later.
            Ok(_) => std::future::pending::<()>().await,
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn gate(&self, name: &str) -> CancellationToken {
        let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
        gates.entry(name.into()).or_default().clone()
    }

    async fn serve(&self, conn: TcpStream) -> std::io::Result<()> {
        conn.set_nodelay(true)?;
        let mut conn = BufReader::new(conn);
        while let Some(req) = read_request(&mut conn).await {
            match self.answer(&req) {
                Answer::Plain(status, headers, body) => {
                    plain(&mut conn, status, &headers, &body).await?;
                }
                Answer::Scripted(reply) => {
                    if !self.send(&mut conn, *reply).await? {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn answer(&self, req: &Seen) -> Answer {
        let path = req.path();
        let mut s = self.state();
        if path == "/mcp" {
            s.mcp_log.push(line(req, true));
            return self.mcp(&s, req);
        }
        if path == "/search" {
            s.search_log.push(line(req, true));
            let (mut status, mut body) = (200, RESULTS.to_owned());
            if let Some(scripted) = s.search.get(s.searched) {
                let (code, rest) = scripted.split_once(' ').unwrap_or((scripted, ""));
                status = code.parse().unwrap_or(200);
                body = rest.to_owned();
            }
            s.searched += 1;
            return json(status, body);
        }
        s.last = Some(Instant::now());
        if req.method == "GET" {
            s.gets.insert(line(req, false));
            return match &s.probe {
                Some((status, body)) => json(*status, body.clone()),
                None => self.get(&s, path),
            };
        }
        s.posts.push(line(req, true));
        if path == "/v1/answer_now" {
            self.gate("answer_now").cancel();
            return json(200, r#"{"applied":true}"#);
        }
        let titled = contains(&req.body, b"Give the task quoted below a title.");
        let found = s.replies.iter().position(|q| {
            if titled {
                q.match_text == "Give the task quoted below"
            } else {
                holds(&req.body, &q.match_text)
            }
        });
        let mut reply = match found {
            Some(i) => s.replies.remove(i),
            None if titled => text(&s.title),
            None => {
                s.problems
                    .push("a generation request had no scripted reply".into());
                crate::reply::status(400, r#"{"error":{"message":"no reply scripted"}}"#)
            }
        };
        for call in &mut reply.calls {
            if call.id.is_empty() {
                s.calls += 1;
                call.id = format!("call_{:02}", s.calls);
            }
            if call.id == "-" {
                call.id.clear();
            }
        }
        Answer::Scripted(Box::new(reply))
    }

    fn get(&self, s: &State, path: &str) -> Answer {
        let llama = matches!(self.protocol.as_str(), "llamacpp" | "basalt");
        let anthropic = self.protocol == "anthropic";
        match path {
            "/props" if llama => json(200, self.props(s)),
            "/v1/models" if !s.models.is_empty() => json(200, s.models.clone()),
            "/v1/models" if anthropic => json(
                200,
                format!(
                    r#"{{"data":[{ANTHROPIC_MODEL}],"has_more":false,"last_id":"test-model"}}"#
                ),
            ),
            "/v1/models" => json(
                200,
                r#"{"object":"list","data":[{"id":"test-model","object":"model","context_length":32768,"status":{"value":"loaded"}}]}"#,
            ),
            p if anthropic && p.starts_with("/v1/models/") => json(200, ANTHROPIC_MODEL),
            _ => json(404, r#"{"error":{"message":"not found"}}"#),
        }
    }

    fn props(&self, s: &State) -> String {
        if !s.props.is_empty() {
            return s.props.clone();
        }
        let extra = if self.protocol == "basalt" {
            r#","build_info":"basalt 0.3.3","basalt":{"version":"0.3.3","capabilities":["answer_now","documents","video"]}"#
        } else {
            ""
        };
        format!(
            r#"{{"default_generation_settings":{{"n_ctx":32768}},"total_slots":1,"model_alias":"test-model","modalities":{{"vision":true}},"chat_template_caps":{{"supports_tool_calls":true,"supports_system_role":true,"supports_reasoning_effort":true,"supports_preserve_reasoning":true}}{extra}}}"#
        )
    }

    fn mcp(&self, s: &State, req: &Seen) -> Answer {
        if req.method != "POST" {
            return Answer::Plain(405, Vec::new(), String::new());
        }
        let message: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let Some(out) = mcp::reply(&message, &s.mcp_version) else {
            return Answer::Plain(202, Vec::new(), String::new());
        };
        let mut headers = Vec::new();
        if message["method"] == "initialize" {
            headers.push(("Mcp-Session-Id".into(), "session-1".into()));
        }
        let (kind, body) = if s.mcp_stream {
            (
                "text/event-stream",
                format!("event: message\ndata: {out}\n\n"),
            )
        } else {
            ("application/json", out)
        };
        headers.push(("Content-Type".into(), kind.into()));
        Answer::Plain(200, headers, body)
    }

    /// Sends a scripted reply. False says the connection is of no more use.
    async fn send(&self, conn: &mut BufReader<TcpStream>, reply: Reply) -> std::io::Result<bool> {
        let mut headers = reply.headers.clone();
        if reply.silent {
            let gate = self.gate(&reply.gate);
            tokio::select! {
                () = gone(conn) => return Ok(false),
                () = gate.cancelled() => {}
            }
            plain(conn, 200, &headers, "").await?;
            return Ok(true);
        }
        let plain_reply = reply.status != 0;
        let kind = match reply.content_type.as_str() {
            "" if plain_reply => "application/json",
            "" => "text/event-stream",
            set => set,
        };
        headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-type"));
        headers.push(("Content-Type".into(), kind.into()));
        if plain_reply {
            plain(conn, reply.status, &headers, &reply.body).await?;
            return Ok(true);
        }
        let frames: Vec<String> = if reply.raw.is_empty() {
            reply.frames(&self.protocol)
        } else {
            reply
                .raw
                .split_inclusive("\n\n")
                .map(str::to_owned)
                .collect()
        };
        let head = head(200, &headers);
        conn.write_all(format!("{head}Transfer-Encoding: chunked\r\n\r\n").as_bytes())
            .await?;
        // A recorded stream that ends on a blank line has one empty frame more,
        // which a gate may stand before.
        let count = frames.len() + usize::from(reply.raw.ends_with("\n\n"));
        for i in 0..count {
            if i == reply.gate_at.max(1) && !reply.gate.is_empty() {
                let gate = self.gate(&reply.gate);
                tokio::select! {
                    () = gone(conn) => return Ok(false),
                    () = gate.cancelled() => {}
                }
            }
            if let Some(frame) = frames.get(i).filter(|f| !f.is_empty()) {
                let chunk = format!("{:x}\r\n{frame}\r\n", frame.len());
                conn.write_all(chunk.as_bytes()).await?;
                conn.flush().await?;
            }
        }
        conn.write_all(b"0\r\n\r\n").await?;
        conn.flush().await?;
        Ok(true)
    }
}
