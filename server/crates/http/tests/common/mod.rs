//! A server over a temporary home, a fake model server it talks to, and a
//! client that speaks to it as a page on the printed URL does.

#![allow(dead_code)]

use engine_api::{Engine, Publisher, TurnState};
use harness_http::{Desktop, Hub, Parts, PickError, Server};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub const TOKEN: &str = "test-token";
pub const HOST: &str = "127.0.0.1:7331";

/// A model server's own answer, from the crate that captured it.
pub fn captured(path: &str) -> String {
    let full = format!(
        "{}/../{path}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("read {full}: {e}"))
}

/// One request a fake server received.
pub struct Asked {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Asked {
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }
}

/// What a fake server answers: the body goes out piece by piece and the
/// connection closes after it, or stays open when `hang` is set.
pub struct Answer {
    pub status: u16,
    pub kind: &'static str,
    pub pieces: Vec<String>,
    pub hang: Option<Arc<AtomicBool>>,
}

impl Answer {
    pub fn json(status: u16, body: impl Into<String>) -> Answer {
        Answer {
            status,
            kind: "application/json",
            pieces: vec![body.into()],
            hang: None,
        }
    }

    pub fn stream(frames: &[String]) -> Answer {
        Answer {
            status: 200,
            kind: "text/event-stream",
            pieces: frames.iter().map(|f| format!("{f}\n\n")).collect(),
            hang: None,
        }
    }

    pub fn missing() -> Answer {
        Answer::json(404, "404 page not found")
    }
}

/// A server on a loopback port, answering each connection from a function.
pub fn serve(answer: impl Fn(&Asked) -> Answer + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let answer = answer.clone();
            std::thread::spawn(move || one(stream, answer.as_ref()));
        }
    });
    url
}

fn one(stream: TcpStream, answer: &dyn Fn(&Asked) -> Answer) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut first = line.split_whitespace();
    let method = first.next().unwrap_or("").to_owned();
    let target = first.next().unwrap_or("").to_owned();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((n, v)) = line.split_once(':') {
            headers.push((n.to_owned(), v.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let out = answer(&Asked {
        method,
        target,
        headers,
        body,
    });
    let mut stream = reader.into_inner();
    let _ = write!(
        stream,
        "HTTP/1.1 {} Scripted\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
        out.status, out.kind
    );
    for piece in out.pieces {
        if stream.write_all(piece.as_bytes()).is_err() {
            return;
        }
    }
    let _ = stream.flush();
    if let Some(done) = out.hang {
        while !done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The fake model server's script.
#[derive(Default)]
pub struct Script {
    standing: Vec<String>,
    queue: VecDeque<Vec<String>>,
    /// Set while every turn's request is to hang, after sending these.
    block: Option<Vec<String>>,
}

fn title(text: &str) -> bool {
    text.starts_with("Give the task quoted below a title.")
}

fn model(script: &Mutex<Script>, done: &Arc<AtomicBool>, asked: &Asked) -> Answer {
    let data = |v: &str| format!("data: {v}");
    match asked.path() {
        "/props" => {
            if asked.target.contains("model=") && !asked.target.contains("autoload=") {
                return Answer::json(500, "model-scoped GET without autoload");
            }
            let name = if asked.target.contains("model=") {
                "props-model.json"
            } else {
                "props-router.json"
            };
            Answer::json(200, captured(&format!("llm/testdata/captured/{name}")))
        }
        "/v1/models" => Answer::json(200, captured("llm/testdata/captured/v1-models.json")),
        "/v1/chat/completions" => {
            let body: Value = serde_json::from_slice(&asked.body).unwrap_or(Value::Null);
            // A completion capped at one token measures the context.
            if body["max_tokens"] == 1 {
                return Answer::stream(&[
                    data(r#"{"choices":[{"delta":{"content":"."},"finish_reason":"length"}]}"#),
                    data(
                        r#"{"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":1,"total_tokens":21}}"#,
                    ),
                    data("[DONE]"),
                ]);
            }
            let last = body["messages"].as_array().and_then(|m| m.last());
            if last.and_then(|m| m["content"].as_str()).is_some_and(title) {
                return Answer::stream(&[
                    data(r#"{"choices":[{"delta":{"content":"A name"},"finish_reason":"stop"}]}"#),
                    data("[DONE]"),
                ]);
            }
            let mut script = script.lock().unwrap();
            if let Some(lead) = &script.block {
                let mut answer = Answer::stream(lead);
                answer.hang = Some(done.clone());
                return answer;
            }
            let frames = script
                .queue
                .pop_front()
                .unwrap_or_else(|| script.standing.clone());
            Answer::stream(&frames)
        }
        _ => Answer::missing(),
    }
}

type Picked = Result<Vec<String>, PickError>;

/// Choosers that answer what a test set.
pub struct FakeDesktop(pub Mutex<Picked>, pub Mutex<Vec<(String, String, bool)>>);

/// Set to make the chooser wait, and set again when its wait is called off.
pub static OPEN_DIALOG: AtomicBool = AtomicBool::new(false);
pub static CLOSED_DIALOG: AtomicBool = AtomicBool::new(false);

impl Desktop for FakeDesktop {
    fn pick<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        _files: bool,
    ) -> engine_api::Boxed<'a, Picked> {
        let out = self.0.lock().unwrap().clone();
        Box::pin(async move {
            if out.as_ref().is_ok_and(|p| p.iter().any(|p| p == "/wait")) {
                OPEN_DIALOG.store(true, Ordering::Relaxed);
                cancel.cancelled().await;
                CLOSED_DIALOG.store(true, Ordering::Relaxed);
            }
            out
        })
    }

    fn run<'a>(
        &'a self,
        _cancel: &'a CancellationToken,
        action: &'a str,
        path: &'a str,
        folder: bool,
    ) -> engine_api::Boxed<'a, Result<(), String>> {
        self.1
            .lock()
            .unwrap()
            .push((action.to_owned(), path.to_owned(), folder));
        let refused = path.ends_with("refused.html");
        Box::pin(async move {
            if refused {
                Err("The desktop refused".to_owned())
            } else {
                Ok(())
            }
        })
    }
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map_or("", |(_, v)| v)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("body is not JSON ({}): {}", self.status, self.text()))
    }
}

fn head(reader: &mut BufReader<TcpStream>) -> Option<(u16, Vec<(String, String)>)> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let status = line.split_whitespace().nth(1)?.parse().ok()?;
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || line.trim().is_empty() {
            return Some((status, headers));
        }
        if let Some((n, v)) = line.split_once(':') {
            headers.push((n.to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
}

/// The body of a chunked stream, as it arrives.
struct Chunked {
    from: BufReader<TcpStream>,
    left: usize,
}

impl Read for Chunked {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.left == 0 {
            let mut line = String::new();
            if self.from.read_line(&mut line)? == 0 {
                return Ok(0);
            }
            if line.trim().is_empty() {
                continue;
            }
            self.left = usize::from_str_radix(line.trim(), 16).unwrap_or(0);
            if self.left == 0 {
                return Ok(0);
            }
        }
        let want = out.len().min(self.left);
        let n = self.from.read(&mut out[..want])?;
        self.left -= n;
        Ok(n)
    }
}

/// Sends a request whose headers are exactly these, and reads the answer.
pub fn exchange(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Response {
    let mut reader = open(addr, method, target, headers, body);
    let (status, headers) = head(&mut reader).expect("no answer");
    let chunked = headers
        .iter()
        .any(|(n, v)| n == "transfer-encoding" && v.contains("chunked"));
    let length = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok());
    let mut out = Vec::new();
    if method == "HEAD" || status == 204 || status == 304 {
    } else if chunked {
        Chunked {
            from: reader,
            left: 0,
        }
        .read_to_end(&mut out)
        .unwrap();
    } else if let Some(length) = length {
        out.resize(length, 0);
        reader.read_exact(&mut out).unwrap();
    } else {
        reader.read_to_end(&mut out).unwrap();
    }
    Response {
        status,
        headers,
        body: out,
    }
}

pub fn open(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> BufReader<TcpStream> {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut head = format!("{method} {target} HTTP/1.1\r\n");
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(head.as_bytes()).unwrap();
    // A body refused part way is answered before it is all sent.
    let _ = stream.write_all(body);
    BufReader::new(stream)
}

/// An event stream being read.
pub struct Events {
    lines: std::io::Lines<BufReader<Chunked>>,
    pub seen: Vec<String>,
}

impl Events {
    /// The next event's payload.
    pub fn next(&mut self) -> Value {
        for line in self.lines.by_ref() {
            let line = line.expect("the stream stopped");
            self.seen.push(line.clone());
            if let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str(data).expect("event is not JSON");
            }
        }
        panic!("the stream ended");
    }

    pub fn take(&mut self, count: usize) -> Vec<Value> {
        (0..count).map(|_| self.next()).collect()
    }
}

pub struct Fixture {
    pub home: tempfile::TempDir,
    pub project: String,
    pub agent: String,
    pub upstream: String,
    pub addr: SocketAddr,
    pub cfg: Arc<config::Store>,
    pub files: Arc<store::Files>,
    pub sessions: Arc<store::Sessions>,
    pub engine: Arc<dyn Engine>,
    pub broker: Arc<perms::Broker>,
    pub hub: Hub,
    pub desktop: Arc<FakeDesktop>,
    pub mcp: mcp::Manager,
    script: Arc<Mutex<Script>>,
    done: Arc<AtomicBool>,
    shutdown: CancellationToken,
    stop: CancellationToken,
    pub runtime: tokio::runtime::Runtime,
    _project: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        self.shutdown.cancel();
        self.broker.cancel_all();
        // The home goes away next, so nothing may still be writing into it.
        self.engine.wait(Duration::from_secs(5));
        self.runtime.block_on(self.mcp.close());
        self.stop.cancel();
    }
}

impl Fixture {
    pub fn new() -> Fixture {
        let home = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        let project = std::fs::canonicalize(project_dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let p = config::Paths::at(home.path().to_str().unwrap());
        p.ensure_dirs().unwrap();
        let cfg = Arc::new(config::Store::open(p.clone()).unwrap());
        let sessions = Arc::new(store::Sessions::open(&p.sessions).unwrap());
        let files = Arc::new(store::Files::open(&p.files).unwrap());
        let uploads = store::Uploads::open(&p.uploads).unwrap();

        let script = Arc::new(Mutex::new(Script::default()));
        let done = Arc::new(AtomicBool::new(false));
        let upstream = {
            let (script, done) = (script.clone(), done.clone());
            serve(move |asked| model(&script, &done, asked))
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        let shutdown = CancellationToken::new();
        let pool = Arc::new(llm::Pool::new());
        let searches = Arc::new(search::Providers::new());
        let hub = Hub::new(runtime.handle().clone());
        let emit = hub.clone();
        let broker = Arc::new(perms::Broker::new(cfg.clone(), move |session, request| {
            emit.publish(session, agent::permission_event(request));
        }));
        let engine = agent::Engine::new(agent::Services {
            shutdown: shutdown.clone(),
            handle: runtime.handle().clone(),
            config: cfg.clone(),
            sessions: sessions.clone(),
            files: files.clone(),
            backends: Arc::new(agent::Clients(pool.clone())),
            searches: searches.clone(),
            broker: broker.clone(),
            publisher: Arc::new(hub.clone()),
        });
        let mcp = mcp::Manager::new(
            &format!("{}/mcp", home.path().to_str().unwrap()),
            "",
            "test",
        );
        engine.set_mcp(Arc::new(mcp.clone()));
        let routines = Arc::new(routines::Store::open(&p.routines).unwrap());
        engine.set_routines(routines.clone());
        let desktop = Arc::new(FakeDesktop(Mutex::new(Ok(Vec::new())), Mutex::default()));

        let stop = CancellationToken::new();
        let guard = runtime.enter();
        let server = Server::new(Parts {
            cfg: cfg.clone(),
            sessions: sessions.clone(),
            files: files.clone(),
            uploads,
            engine: engine.clone(),
            runner: engine.clone(),
            routines,
            broker: broker.clone(),
            pool,
            searches,
            mcp: mcp.clone(),
            hub: hub.clone(),
            desktop: desktop.clone(),
            token: TOKEN.to_owned(),
            listen: HOST.to_owned(),
            version: "0.1.0-test".to_owned(),
        });
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let addr = listener.local_addr().unwrap();
        runtime.spawn(server.serve(listener, stop.clone(), Duration::from_secs(1)));
        drop(guard);

        let mut f = Fixture {
            home,
            project: project.clone(),
            agent: String::new(),
            upstream: upstream.clone(),
            addr,
            cfg,
            files,
            sessions,
            engine,
            broker,
            hub,
            desktop,
            mcp,
            script,
            done,
            shutdown,
            stop,
            runtime,
            _project: project_dir,
        };
        f.ok("POST", "/api/projects", json!({"path": project}));
        // One agent answers for the harness, and every session takes it.
        f.agent = f.add_agent(json!({"name": "Local", "url": upstream, "model": "Alpha-12B"}));
        f
    }

    pub fn frames(&self, frames: &[String]) {
        self.script.lock().unwrap().standing = frames.to_vec();
    }

    /// Answers one request with these, ahead of the standing frames.
    pub fn next_frames(&self, frames: &[String]) {
        self.script.lock().unwrap().queue.push_back(frames.to_vec());
    }

    /// Every turn's request hangs until the test ends, after sending `lead`.
    pub fn block(&self, lead: &[String]) {
        self.script.lock().unwrap().block = Some(lead.to_vec());
    }

    pub fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Response {
        exchange(self.addr, method, target, headers, body)
    }

    pub fn authed() -> [(&'static str, &'static str); 2] {
        [("Host", HOST), ("Authorization", "Bearer test-token")]
    }

    pub fn raw(&self, method: &str, target: &str, body: &[u8]) -> Response {
        self.request(method, target, &Self::authed(), body)
    }

    pub fn call(&self, method: &str, target: &str, body: Value) -> Response {
        let bytes = if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(&body).unwrap()
        };
        self.raw(method, target, &bytes)
    }

    pub fn get(&self, target: &str) -> Response {
        self.raw("GET", target, b"")
    }

    /// A call that has to succeed, answering its body.
    pub fn ok(&self, method: &str, target: &str, body: Value) -> Value {
        let w = self.call(method, target, body);
        assert!(
            w.status < 300,
            "{method} {target} = {} {}",
            w.status,
            w.text()
        );
        if w.body.is_empty() {
            Value::Null
        } else {
            w.json()
        }
    }

    pub fn read(&self, target: &str) -> Value {
        self.get(target).json()
    }

    /// The status of a call.
    pub fn status(&self, method: &str, target: &str, body: Value) -> u16 {
        self.call(method, target, body).status
    }

    pub fn add_agent(&self, body: Value) -> String {
        let w = self.call("POST", "/api/agents", body);
        assert_eq!(w.status, 201, "{}", w.text());
        w.json()["saved"]["id"].as_str().unwrap().to_owned()
    }

    /// An agent's record as the agents route lists it.
    pub fn agent_record(&self, id: &str) -> Value {
        let all = self.read("/api/agents");
        all["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    }

    pub fn point_at(&self, url: &str, protocol: &str) {
        self.ok(
            "PUT",
            &format!("/api/agents/{}", self.agent),
            json!({"url": url, "protocol": protocol}),
        );
    }

    pub fn new_session(&self) -> String {
        let made = self.ok("POST", "/api/sessions", json!({"project": self.project}));
        let id = made["id"].as_str().unwrap().to_owned();
        self.wait_idle(&id);
        id
    }

    pub fn session(&self, id: &str) -> Value {
        self.read(&format!("/api/sessions/{id}"))
    }

    pub fn send(&self, id: &str, text: &str) -> Response {
        self.call(
            "POST",
            &format!("/api/sessions/{id}/message"),
            json!({"text": text}),
        )
    }

    pub fn wait_idle(&self, id: &str) {
        wait("the session is idle", || {
            self.engine.state(id) == TurnState::Idle
        });
    }

    pub fn wait_streaming(&self, id: &str) {
        wait("the turn waits on the model", || {
            self.engine.state(id) == TurnState::Streaming
        });
    }

    pub fn events(&self, target: &str, extra: &[(&str, &str)]) -> Events {
        let mut headers = Self::authed().to_vec();
        headers.extend_from_slice(extra);
        let mut reader = open(self.addr, "GET", target, &headers, b"");
        let (status, _) = head(&mut reader).expect("no answer");
        assert_eq!(status, 200);
        Events {
            lines: BufReader::new(Chunked {
                from: reader,
                left: 0,
            })
            .lines(),
            seen: Vec::new(),
        }
    }

    pub fn write(&self, path: &str, data: &[u8]) {
        let full = std::path::Path::new(&self.project).join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, data).unwrap();
    }
}

pub fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "gave up waiting until {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn query(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
