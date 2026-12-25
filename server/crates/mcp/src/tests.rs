//! The client and the manager against a scripted server, run as a child
//! process over stdio and in this process over HTTP.

use crate::manager::{Manager, ServerStatus, State};
use crate::{
    CallResult, Client, Content, Error, Kind, MAX_IMAGES, Options, ResourceContents, render,
};
use base64::Engine as _;
use mcp_types::{HttpSpec, Offered, Server, Spec, StdioSpec, Transport, wire_name};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const LATEST: &str = "2025-06-18";
const HELPER: [&str; 3] = ["tests::helper_process", "--exact", "--nocapture"];
const MINUTE: Duration = Duration::from_secs(60);

type Emit = Arc<dyn Fn(Value) + Send + Sync>;
type Extra = Box<dyn Fn() -> String + Send + Sync>;

/// A scripted server. `emit` sends a frame to the client.
struct Fake {
    version: String,
    emit: Mutex<Emit>,
    cancelled: Mutex<Vec<String>>,
    roots: Mutex<String>,
    slow: Mutex<HashMap<String, mpsc::Sender<()>>>,
    extra: HashMap<&'static str, Extra>,
}

fn tiny_png() -> String {
    base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nfake")
}

fn text(s: &str) -> Value {
    json!({"type": "text", "text": s})
}

impl Fake {
    fn new(version: &str, emit: Emit) -> Fake {
        Fake {
            version: if version.is_empty() { LATEST } else { version }.to_owned(),
            emit: Mutex::new(emit),
            cancelled: Mutex::default(),
            roots: Mutex::default(),
            slow: Mutex::default(),
            extra: HashMap::new(),
        }
    }

    fn send(&self, frame: Value) {
        let emit = self.emit.lock().unwrap().clone();
        emit(frame);
    }

    fn reply(&self, m: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": m["id"], "result": result}));
    }

    fn fail(&self, m: &Value, code: i64, message: String) {
        let error = json!({"code": code, "message": message});
        self.send(json!({"jsonrpc": "2.0", "id": m["id"], "error": error}));
    }

    fn handle(&self, m: &Value) {
        let method = m["method"].as_str().unwrap_or_default();
        if method.is_empty() {
            if m["id"] == "srv-1" && m.get("error").is_some() {
                *self.roots.lock().unwrap() = m["error"]["code"].to_string();
            }
            return;
        }
        match method {
            "initialize" => self.reply(
                m,
                json!({
                    "protocolVersion": self.version,
                    "capabilities": {"tools": {"listChanged": true}},
                    "serverInfo": {"name": "fake", "version": "1.0"},
                    "instructions": "Use the fake.",
                }),
            ),
            // A server may ask the client something it never offered.
            "notifications/initialized" => {
                self.send(json!({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list"}));
            }
            "notifications/cancelled" => {
                let id = m["params"]["requestId"].to_string();
                let reason = m["params"]["reason"].as_str().unwrap_or_default();
                self.cancelled
                    .lock()
                    .unwrap()
                    .push(format!("{id} {reason}"));
                if let Some(stop) = self.slow.lock().unwrap().remove(&id) {
                    let _ = stop.send(());
                }
            }
            "ping" => self.reply(m, json!({})),
            "tools/list" => {
                let object = json!({"type": "object"});
                if m["params"]["cursor"]
                    .as_str()
                    .unwrap_or_default()
                    .is_empty()
                {
                    let echo =
                        json!({"type": "object", "properties": {"text": {"type": "string"}}});
                    self.reply(
                        m,
                        json!({"tools": [
                            {"name": "echo", "description": "Echoes.", "inputSchema": echo},
                            {"description": "No name."},
                            {"name": "bad_schema", "inputSchema": "string"},
                            {"name": "noschema"},
                        ], "nextCursor": "page2"}),
                    );
                } else {
                    self.reply(
                        m,
                        json!({"tools": [
                            {"name": "echo", "inputSchema": object},
                            {"name": "image", "inputSchema": object},
                            {"name": "slow", "inputSchema": object},
                        ]}),
                    );
                }
            }
            "tools/call" => self.call(m),
            other => {
                if !m["id"].is_null() {
                    self.fail(m, -32601, format!("no {other}"));
                }
            }
        }
    }

    fn call(&self, m: &Value) {
        let name = m["params"]["name"].as_str().unwrap_or_default();
        if let Some(extra) = self.extra.get(name) {
            let out = extra();
            return self.reply(m, json!({"content": [text(&out)]}));
        }
        match name {
            "echo" => {
                let args = m["params"]["arguments"].to_string();
                self.reply(m, json!({"content": [text(&args)]}));
            }
            "slow" => {
                let (stop, stopped) = mpsc::channel();
                self.slow.lock().unwrap().insert(m["id"].to_string(), stop);
                let emit = self.emit.lock().unwrap().clone();
                let late =
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [text("late")]}});
                std::thread::spawn(move || {
                    if stopped.recv_timeout(Duration::from_secs(5)).is_err() {
                        emit(late);
                    }
                });
            }
            "report" => {
                let out = json!({
                    "cancelled": *self.cancelled.lock().unwrap(),
                    "roots": *self.roots.lock().unwrap(),
                });
                self.reply(m, json!({"content": [text(&out.to_string())]}));
            }
            "notify" => {
                self.reply(m, json!({"content": [text("ok")]}));
                self.send(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
            }
            other => self.fail(m, -32602, format!("unknown tool {other}")),
        }
    }
}

fn put(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

/// The fake server run as a child process. It does nothing unless the test
/// binary was started as one.
#[test]
fn helper_process() {
    let Ok(mode) = std::env::var("MCP_FAKE") else {
        return;
    };
    // Whatever the test runner printed ends before the first frame.
    put(b"\n");
    let version = if mode == "badversion" {
        "1999-01-01"
    } else {
        ""
    };
    let mut fake = Fake::new(
        version,
        Arc::new(|v: Value| put(format!("{v}\n").as_bytes())),
    );
    fake.extra.insert("die", Box::new(|| std::process::exit(2)));
    fake.extra.insert(
        "whoami",
        Box::new(|| {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let dir = std::env::current_dir().unwrap_or_default();
            format!("{} in {}", args.join(" "), dir.display())
        }),
    );
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(m) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match mode.as_str() {
            "silent" => continue,
            "crash" => {
                eprintln!("starting\nboom: no token");
                std::process::exit(3);
            }
            "noise" => {
                put(b"not json\n");
                put(&vec![b'x'; crate::jsonrpc::MAX_FRAME + 10]);
                put(b"\n");
            }
            _ => {}
        }
        fake.handle(&m);
    }
    std::process::exit(0);
}

fn program() -> String {
    std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn stdio_spec(mode: &str) -> Spec {
    Spec::Stdio(StdioSpec {
        command: program(),
        args: HELPER.map(str::to_owned).to_vec(),
        env: vec![format!("MCP_FAKE={mode}")],
        dir: String::new(),
    })
}

async fn start(spec: &Spec, options: Options) -> Result<Client, Error> {
    let limit = Some(Duration::from_secs(10));
    Client::start(&CancellationToken::new(), limit, spec, options).await
}

async fn call(c: &Client, name: &str, args: &str) -> Result<CallResult, Error> {
    c.call_tool(&CancellationToken::new(), None, name, args)
        .await
}

fn first_text(r: &CallResult) -> &str {
    &r.content[0].text
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_exchange() {
    let (notes, mut noted) = tokio::sync::mpsc::channel::<String>(4);
    let options = Options {
        version: "test".to_owned(),
        on_notify: Some(Box::new(move |m: &str| {
            let _ = notes.try_send(m.to_owned());
        })),
        ..Options::default()
    };
    let c = start(&stdio_spec("ok"), options).await.unwrap();
    let cancel = CancellationToken::new();

    assert_eq!(c.info().name, "fake");
    assert_eq!(c.info().protocol, LATEST);
    assert_eq!(c.info().instructions, "Use the fake.");
    c.ping(&cancel).await.unwrap();

    let (tools, dropped) = c.list_tools(&cancel, None).await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["echo", "noschema", "image", "slow"]);
    assert_eq!(
        tools[1].input_schema.get(),
        r#"{"type":"object","properties":{}}"#
    );
    assert_eq!(tools[0].description, "Echoes.");
    assert_eq!(dropped.len(), 3, "{dropped:?}");

    let r = call(&c, "echo", r#"{"text":"hi"}"#).await.unwrap();
    assert_eq!(first_text(&r), r#"{"text":"hi"}"#);
    assert_eq!(first_text(&call(&c, "echo", "").await.unwrap()), "{}");
    assert!(call(&c, "echo", "[1]").await.is_err());
    assert_eq!(
        call(&c, "nope", "").await.unwrap_err().kind,
        Kind::Rpc(-32602)
    );

    let limit = Some(Duration::from_millis(100));
    let slow = c.call_tool(&cancel, limit, "slow", "").await.unwrap_err();
    assert_eq!(slow.kind, Kind::Deadline);

    call(&c, "notify", "").await.unwrap();
    let note = tokio::time::timeout(Duration::from_secs(5), noted.recv()).await;
    assert_eq!(note.unwrap().unwrap(), "notifications/tools/list_changed");

    // The cancel notification is sent in the background.
    let began = Instant::now();
    let report: Value = loop {
        let r = call(&c, "report", "").await.unwrap();
        let report: Value = serde_json::from_str(first_text(&r)).unwrap();
        let sent = report["cancelled"]
            .as_array()
            .is_some_and(|a| !a.is_empty());
        if sent || began.elapsed() > Duration::from_secs(5) {
            break report;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let cancelled = report["cancelled"].as_array().unwrap();
    assert_eq!(cancelled.len(), 1, "{report}");
    assert!(
        cancelled[0].as_str().unwrap().ends_with(" timed out"),
        "{report}"
    );
    assert_eq!(report["roots"], "-32601");
    c.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_crash_reports_stderr() {
    let e = start(&stdio_spec("crash"), Options::default())
        .await
        .err()
        .unwrap();
    assert_eq!(e.kind, Kind::Closed, "{e}");
    assert!(e.to_string().contains("boom: no token"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_silent_times_out() {
    let began = Instant::now();
    let limit = Some(Duration::from_millis(300));
    let started = Client::start(
        &CancellationToken::new(),
        limit,
        &stdio_spec("silent"),
        Options::default(),
    )
    .await;
    assert_eq!(started.err().unwrap().kind, Kind::Deadline);
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_refuses_version() {
    let e = start(&stdio_spec("badversion"), Options::default())
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("1999-01-01"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_skips_noise() {
    let c = start(&stdio_spec("noise"), Options::default())
        .await
        .unwrap();
    c.ping(&CancellationToken::new()).await.unwrap();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_missing_command() {
    let spec = Spec::Stdio(StdioSpec {
        command: "/no/such/server".to_owned(),
        ..StdioSpec::default()
    });
    assert!(start(&spec, Options::default()).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn stdio_close_ends_calls() {
    let c = Arc::new(start(&stdio_spec("ok"), Options::default()).await.unwrap());
    let other = c.clone();
    let under_way = tokio::spawn(async move { call(&other, "slow", "").await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    c.close().await;
    let done = tokio::time::timeout(Duration::from_secs(5), under_way).await;
    assert_eq!(done.unwrap().unwrap().unwrap_err().kind, Kind::Closed);
}

/// The fake over Streamable HTTP: JSON for most answers, an event stream for
/// tool calls, one session, and 202 for what has no answer.
struct HttpFake {
    fake: Arc<Fake>,
    url: String,
    waiting: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<Value>>>>,
    deleted: AtomicBool,
    stale: AtomicBool,
    missing: Mutex<Vec<String>>,
}

impl HttpFake {
    async fn serve() -> Arc<HttpFake> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let waiting: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<Value>>>> =
            Arc::default();
        let route = waiting.clone();
        // Server requests and notifications are dropped: there is no stream
        // for them.
        let emit: Emit = Arc::new(move |m: Value| {
            if m.get("method").is_some() {
                return;
            }
            if let Some(tx) = route.lock().unwrap().remove(&m["id"].to_string()) {
                let _ = tx.send(m);
            }
        });
        let fake = Arc::new(HttpFake {
            fake: Arc::new(Fake::new("", emit)),
            url,
            waiting,
            deleted: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            missing: Mutex::default(),
        });
        let serving = fake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let fake = serving.clone();
                tokio::spawn(async move { fake.answer(stream).await });
            }
        });
        fake
    }

    fn spec(&self, key: &str) -> Spec {
        let mut headers = BTreeMap::new();
        if !key.is_empty() {
            headers.insert("X-Key".to_owned(), key.to_owned());
        }
        Spec::Http(HttpSpec {
            url: self.url.clone(),
            headers,
        })
    }

    async fn answer(&self, mut stream: TcpStream) {
        let mut raw = Vec::new();
        let mut chunk = [0; 4096];
        let (head, body) = loop {
            let Ok(n) = stream.read(&mut chunk).await else {
                return;
            };
            if n == 0 {
                return;
            }
            raw.extend_from_slice(&chunk[..n]);
            let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            if raw.len() >= end + 4 + length {
                break (head, raw[end + 4..end + 4 + length].to_vec());
            }
        };
        let header = |name: &str| {
            head.lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
                .map(str::trim)
                .unwrap_or_default()
        };
        if header("x-key") != "secret" {
            return respond(&mut stream, "401 Unauthorized", "text/plain", "", "no").await;
        }
        if head.starts_with("delete ") {
            self.deleted
                .store(header("mcp-session-id") == "sess-1", Ordering::SeqCst);
            return respond(&mut stream, "200 OK", "text/plain", "", "").await;
        }
        let m: Value = serde_json::from_slice(&body).unwrap_or_default();
        let method = m["method"].as_str().unwrap_or_default().to_owned();
        if method == "initialize" {
            self.stale.store(false, Ordering::SeqCst);
        } else {
            if self.stale.load(Ordering::SeqCst) || header("mcp-session-id") != "sess-1" {
                return respond(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    "",
                    "unknown session",
                )
                .await;
            }
            if header("mcp-protocol-version") != LATEST {
                self.missing.lock().unwrap().push(method.clone());
            }
        }
        if m["id"].is_null() || method.is_empty() {
            self.fake.handle(&m);
            return respond(&mut stream, "202 Accepted", "text/plain", "", "").await;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.waiting.lock().unwrap().insert(m["id"].to_string(), tx);
        let session = if method == "initialize" {
            "Mcp-Session-Id: sess-1\r\n"
        } else {
            ""
        };
        let fake = self.fake.clone();
        let asked = m.clone();
        tokio::task::spawn_blocking(move || fake.handle(&asked));
        let reply = tokio::select! {
            reply = rx => reply,
            _ = stream.read(&mut chunk) => return,
        };
        let Ok(reply) = reply else { return };
        if method == "tools/call" {
            let events =
                format!(": comment\n\nevent: other\ndata: {{}}\n\nid: 1\ndata: {reply}\n\n");
            return respond(&mut stream, "200 OK", "text/event-stream", session, &events).await;
        }
        let kind = "application/json; charset=utf-8";
        respond(&mut stream, "200 OK", kind, session, &reply.to_string()).await;
    }
}

async fn respond(stream: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &str) {
    let text = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(text.as_bytes()).await;
    let _ = stream.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn streamable_http() {
    let h = HttpFake::serve().await;
    let c = start(&h.spec("secret"), Options::default()).await.unwrap();
    let cancel = CancellationToken::new();
    let (tools, _) = c.list_tools(&cancel, None).await.unwrap();
    assert_eq!(tools.len(), 4);
    let r = call(&c, "echo", r#"{"text":"hi"}"#).await.unwrap();
    assert_eq!(first_text(&r), r#"{"text":"hi"}"#);
    let limit = Some(Duration::from_millis(100));
    let slow = c.call_tool(&cancel, limit, "slow", "").await.unwrap_err();
    assert_eq!(slow.kind, Kind::Deadline);
    assert!(h.missing.lock().unwrap().is_empty());
    c.close().await;
    assert!(
        h.deleted.load(Ordering::SeqCst),
        "the session was not deleted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn http_stale_session() {
    let h = HttpFake::serve().await;
    let c = start(&h.spec("secret"), Options::default()).await.unwrap();
    h.stale.store(true, Ordering::SeqCst);
    let e = c.ping(&CancellationToken::new()).await.unwrap_err();
    assert_eq!(e.kind, Kind::Closed, "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn http_refused_credential() {
    let h = HttpFake::serve().await;
    let e = start(&h.spec(""), Options::default()).await.err().unwrap();
    assert!(e.to_string().contains("HTTP 401"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn http_refuses_address() {
    let spec = Spec::Http(HttpSpec {
        url: "ftp://x".to_owned(),
        headers: BTreeMap::new(),
    });
    assert!(start(&spec, Options::default()).await.is_err());
}

fn fake_server(name: &str) -> Server {
    Server {
        name: name.to_owned(),
        enabled: true,
        transport: Transport::Stdio,
        command: program(),
        args: HELPER.map(str::to_owned).to_vec(),
        env: BTreeMap::from([("MCP_FAKE".to_owned(), "ok".to_owned())]),
        ..Server::default()
    }
}

struct Dir(tempfile::TempDir);

impl Dir {
    fn new() -> Dir {
        Dir(tempfile::tempdir().unwrap())
    }

    fn manager(&self, servers: &[Server], backoff: &[Duration]) -> Manager {
        let root = self.0.path().to_string_lossy();
        let m = Manager::with_backoff(&format!("{root}/mcp"), &root, "test", backoff);
        m.configure(servers);
        m
    }
}

const SECOND: [Duration; 1] = [Duration::from_secs(1)];

fn wires(offered: &[Offered]) -> Vec<&str> {
    offered.iter().map(|o| o.wire.as_str()).collect()
}

fn state_of(m: &Manager, name: &str) -> ServerStatus {
    m.status()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_default()
}

async fn tools(m: &Manager, project: &str) -> (Vec<Offered>, Vec<String>) {
    m.tools(&CancellationToken::new(), project).await
}

async fn run(
    m: &Manager,
    project: &str,
    server: &str,
    tool: &str,
    args: &str,
) -> Result<mcp_types::Rendered, crate::CallError> {
    m.call_tool(
        &CancellationToken::new(),
        project,
        server,
        tool,
        args,
        MINUTE,
    )
    .await
}

async fn wait_for(cond: impl Fn() -> bool) {
    let began = Instant::now();
    while !cond() {
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "condition never held"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_lazy_start_and_cache() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &SECOND);
    let st = state_of(&m, "fake");
    assert_eq!((st.state, st.tools.len()), (State::Idle, 0));
    let (offered, notes) = tools(&m, "/p").await;
    assert_eq!(
        wires(&offered),
        [
            "mcp__fake__echo",
            "mcp__fake__image",
            "mcp__fake__noschema",
            "mcp__fake__slow"
        ]
    );
    assert!(notes.is_empty(), "{notes:?}");
    let st = state_of(&m, "fake");
    assert_eq!((st.state, st.running), (State::Running, 1));
    assert!(std::fs::metadata(m.cache_path("fake")).is_ok());
    let r = run(&m, "/p", "fake", "echo", r#"{"text":"x"}"#)
        .await
        .unwrap();
    assert_eq!(r.text, r#"{"text":"x"}"#);
    assert!(run(&m, "/p", "nope", "echo", "").await.is_err());
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_disabled_tools() {
    let dir = Dir::new();
    let mut s = fake_server("fake");
    s.disabled = vec!["image".to_owned(), "slow".to_owned()];
    let m = dir.manager(&[s.clone()], &SECOND);
    let (offered, _) = tools(&m, "").await;
    assert_eq!(wires(&offered), ["mcp__fake__echo", "mcp__fake__noschema"]);
    assert_eq!(state_of(&m, "fake").tools.len(), 4);
    s.disabled.clear();
    m.configure(&[s.clone()]);
    assert_eq!(state_of(&m, "fake").state, State::Running);
    assert_eq!(tools(&m, "").await.0.len(), 4);
    // A turn offered echo before it was switched off cannot call it.
    s.disabled = vec!["echo".to_owned()];
    m.configure(&[s]);
    let e = run(&m, "", "fake", "echo", "").await.unwrap_err();
    assert!(e.message.contains("turned off"), "{e}");
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_crash_keeps_schemas() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &[Duration::from_millis(300)]);
    tools(&m, "").await;
    let e = run(&m, "", "fake", "die", "").await.unwrap_err();
    assert!(e.message.contains("stopped during the call"), "{e}");
    wait_for(|| state_of(&m, "fake").state == State::Failed).await;
    assert_eq!(tools(&m, "").await.0.len(), 4);
    let e = run(&m, "", "fake", "echo", "").await.unwrap_err();
    assert!(e.not_running, "{e}");
    tokio::time::sleep(Duration::from_millis(350)).await;
    run(&m, "", "fake", "echo", "").await.unwrap();
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_disk_cache() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &SECOND);
    tools(&m, "").await;
    m.close().await;

    let mut broken = fake_server("fake");
    broken.command = "/no/such/server".to_owned();
    let mut other = broken.clone();
    other.name = "other".to_owned();
    let m = dir.manager(&[broken, other], &SECOND);
    let (offered, notes) = tools(&m, "").await;
    assert_eq!(offered.len(), 4);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("other"), "{notes:?}");
    let st = state_of(&m, "fake");
    assert_eq!((st.state, st.tools.len()), (State::Failed, 4));
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_per_project() {
    let dir = Dir::new();
    let mut s = fake_server("fake");
    s.cwd = "{project}".to_owned();
    let m = dir.manager(&[s], &SECOND);
    let (a, b) = (Dir::new(), Dir::new());
    for project in [&a, &b] {
        let path = project.0.path().to_string_lossy().into_owned();
        let r = run(&m, &path, "fake", "whoami", "").await.unwrap();
        let real = std::fs::canonicalize(&path).unwrap();
        assert!(r.text.ends_with(&*real.to_string_lossy()), "{}", r.text);
    }
    assert_eq!(state_of(&m, "fake").running, 2);
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_configure_restarts_on_change() {
    let dir = Dir::new();
    let mut s = fake_server("fake");
    let m = dir.manager(&[s.clone()], &SECOND);
    tools(&m, "").await;
    s.allow = vec!["echo".to_owned()];
    m.configure(&[s.clone()]);
    assert_eq!(state_of(&m, "fake").state, State::Running);
    s.args.push("--quiet".to_owned());
    m.configure(&[s.clone()]);
    assert_eq!(state_of(&m, "fake").state, State::Idle);
    s.enabled = false;
    m.configure(&[s]);
    assert!(!m.enabled());
    assert!(tools(&m, "").await.0.is_empty());
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_list_changed() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &SECOND);
    tools(&m, "").await;
    run(&m, "", "fake", "notify", "").await.unwrap();
    wait_for(|| m.is_dirty("fake")).await;
    tools(&m, "").await;
    assert!(!m.is_dirty("fake"));
    m.close().await;
}

fn listed(name: &str, title: &str, description: &str) -> crate::Tool {
    crate::Tool {
        name: name.to_owned(),
        title: title.to_owned(),
        description: description.to_owned(),
        input_schema: serde_json::value::RawValue::from_string("{}".to_owned())
            .unwrap()
            .into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_names_and_order() {
    let missing = |name: &str| Server {
        command: "/no/such".to_owned(),
        args: Vec::new(),
        ..fake_server(name)
    };
    let dir = Dir::new();
    let m = dir.manager(&[missing("b"), missing("a")], &SECOND);
    let long = "d".repeat(2010);
    m.put_tools(
        "a",
        vec![
            listed("z", "", ""),
            listed("x.y", "", &long),
            listed("x_y", "", ""),
            listed(&"n".repeat(70), "", ""),
        ],
    );
    m.put_tools("b", vec![listed("t", "Titled", "")]);
    let (offered, notes) = tools(&m, "").await;
    assert_eq!(wires(&offered), ["mcp__a__x_y", "mcp__a__z", "mcp__b__t"]);
    assert_eq!(offered[0].tool, "x.y");
    assert_eq!(offered[0].description.chars().count(), 2001);
    assert_eq!(offered[2].description, "Titled");
    assert_eq!(notes.len(), 2, "{notes:?}");
    m.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_closed_runs_nothing() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &SECOND);
    tools(&m, "").await;
    m.close().await;
    assert!(run(&m, "", "fake", "echo", "").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_probe() {
    let dir = Dir::new();
    let m = dir.manager(&[fake_server("fake")], &SECOND);
    let (info, listed, notes) = m
        .probe(&CancellationToken::new(), &fake_server("fake"), "")
        .await
        .unwrap();
    assert_eq!(
        (info.name.as_str(), listed.len(), notes.len()),
        ("fake", 4, 3)
    );
    let st = state_of(&m, "fake");
    assert_eq!((st.state, st.tools.len()), (State::Idle, 4));
    m.close().await;
}

/// A tool switched off while its server starts is refused once it is up.
#[tokio::test(flavor = "multi_thread")]
async fn manager_refuses_a_tool_switched_off_during_start() {
    let h = HttpFake::serve().await;
    let (held_tx, held) = mpsc::channel();
    let (gate, gate_rx) = mpsc::channel::<()>();
    let gate_rx = Mutex::new(Some(gate_rx));
    let route = h.fake.emit.lock().unwrap().clone();
    *h.fake.emit.lock().unwrap() = Arc::new(move |m: Value| {
        let first = gate_rx.lock().unwrap().take();
        if let Some(gate) = first {
            let _ = held_tx.send(());
            let _ = gate.recv();
        }
        route(m);
    });
    let mut s = Server {
        transport: Transport::Http,
        url: h.url.clone(),
        headers: BTreeMap::from([("X-Key".to_owned(), "secret".to_owned())]),
        args: Vec::new(),
        env: BTreeMap::new(),
        command: String::new(),
        ..fake_server("fake")
    };
    let dir = Dir::new();
    let m = dir.manager(&[s.clone()], &SECOND);
    let other = m.clone();
    let under_way = tokio::spawn(async move { run(&other, "", "fake", "echo", "{}").await });
    tokio::task::spawn_blocking(move || held.recv())
        .await
        .unwrap()
        .unwrap();
    s.disabled = vec!["echo".to_owned()];
    m.configure(&[s]);
    gate.send(()).unwrap();
    let e = under_way.await.unwrap().unwrap_err();
    assert!(e.message.contains("turned off"), "{e}");
    m.close().await;
}

#[test]
fn render_blocks() {
    let png = tiny_png();
    let block = |kind: &str, mime: &str, data: &str| Content {
        kind: kind.to_owned(),
        mime_type: mime.to_owned(),
        data: data.to_owned(),
        ..Content::default()
    };
    let resource = |uri: &str, text: &str, blob: &str| Content {
        kind: "resource".to_owned(),
        resource: Some(ResourceContents {
            uri: uri.to_owned(),
            text: text.to_owned(),
            blob: blob.to_owned(),
            ..ResourceContents::default()
        }),
        ..Content::default()
    };
    let r = render(&CallResult {
        content: vec![
            Content {
                kind: "text".to_owned(),
                text: "A picture.".to_owned(),
                ..Content::default()
            },
            block("image", "image/png", &png),
            block("image", "image/tiff", &png),
            block("image", "image/png", "%%%"),
            Content {
                kind: "resource_link".to_owned(),
                uri: "file:///a.txt".to_owned(),
                name: "a.txt".to_owned(),
                mime_type: "text/plain".to_owned(),
                ..Content::default()
            },
            resource("file:///b.md", "# B", ""),
            resource("file:///c.bin", "", "AAAA"),
            block("audio", "audio/wav", ""),
            block("video", "", ""),
        ],
        structured: gostd::from_str(r#"{"ignored":true}"#).unwrap(),
        is_error: false,
    });
    let want = [
        "A picture.",
        "[image, image/tiff, not shown: the model takes PNG, JPEG, GIF or WebP]",
        "[image, image/png, not shown: the data is not valid base64]",
        "[resource link: a.txt, file:///a.txt, text/plain]",
        "[resource: file:///b.md]\n# B",
        "[resource: file:///c.bin, binary, not shown]",
        "[audio, audio/wav, not shown]",
        "[video content, not shown]",
    ]
    .join("\n\n");
    assert_eq!(r.text, want);
    assert_eq!(r.images.len(), 1);
    assert_eq!(r.images[0].mime, "image/png");
    assert!(r.images[0].data.starts_with(b"\x89PNG"));
}

#[test]
fn render_image_cap() {
    let block = Content {
        kind: "image".to_owned(),
        mime_type: "image/png".to_owned(),
        data: tiny_png(),
        ..Content::default()
    };
    let r = render(&CallResult {
        content: vec![block; MAX_IMAGES + 2],
        ..CallResult::default()
    });
    assert_eq!(r.images.len(), MAX_IMAGES);
    assert_eq!(r.text.matches("at most").count(), 2, "{}", r.text);
}

#[test]
fn render_structured_and_empty() {
    let r = render(&CallResult {
        structured: gostd::from_str(r#"{"temp":21}"#).unwrap(),
        is_error: true,
        ..CallResult::default()
    });
    assert_eq!(r.text, "{\n  \"temp\": 21\n}");
    assert!(r.is_error);
    assert_eq!(
        render(&CallResult::default()).text,
        "(the tool returned nothing)"
    );
}

#[test]
fn wire_names() {
    assert_eq!(
        wire_name("figma", "get_code").as_deref(),
        Some("mcp__figma__get_code")
    );
    assert_eq!(
        wire_name("gh", "list.issues v2").as_deref(),
        Some("mcp__gh__list_issues_v2")
    );
    assert_eq!(wire_name("x", &"a".repeat(60)), None);
    assert_eq!(wire_name("", "a"), None);
    assert_eq!(wire_name("x", ""), None);
}

/// Answers each request on an event stream it then leaves open.
async fn open_ended() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::AtomicUsize;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let open = Arc::new(AtomicUsize::new(0));
    let count = open.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let count = count.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut chunk = [0; 4096];
                let message = loop {
                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    seen.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&seen);
                    if let Some((_, body)) = text.split_once("\r\n\r\n")
                        && let Ok(m) = serde_json::from_str::<Value>(body)
                    {
                        break m;
                    }
                };
                if message.get("id").is_none() {
                    respond(&mut stream, "202 Accepted", "text/plain", "", "").await;
                    return;
                }
                let result = match message["method"].as_str() {
                    Some("initialize") => json!({"protocolVersion": LATEST, "capabilities": {}}),
                    _ => json!({"content": [text("x")]}),
                };
                let event = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
                let out = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {event}\n\n"
                );
                let _ = stream.write_all(out.as_bytes()).await;
                count.fetch_add(1, Ordering::SeqCst);
                while stream.read(&mut chunk).await.is_ok_and(|n| n > 0) {}
                count.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (url, open)
}

#[tokio::test(flavor = "multi_thread")]
async fn http_answered_streams_are_closed() {
    let (url, open) = open_ended().await;
    let spec = Spec::Http(mcp_types::HttpSpec {
        url,
        ..Default::default()
    });
    let c = start(&spec, Options::default()).await.unwrap();
    for _ in 0..5 {
        call(&c, "echo", "{}").await.unwrap();
    }
    wait_for(|| open.load(Ordering::SeqCst) == 0).await;
    c.close().await;
}

/// The server sends many requests and never reads an answer. The flood is
/// finite, so a client that does not hold it back still uses little memory.
#[tokio::test(flavor = "multi_thread")]
async fn a_flood_of_requests_is_held_back() {
    let ping = r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#;
    let spec = Spec::Stdio(StdioSpec {
        command: "sh".to_owned(),
        args: vec![
            "-c".to_owned(),
            format!("yes '{ping}' | head -n 20000; exec sleep 5"),
        ],
        ..StdioSpec::default()
    });
    let started = tokio::spawn(async move {
        let limit = Some(Duration::from_secs(2));
        Client::start(&CancellationToken::new(), limit, &spec, Options::default()).await
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let tasks = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    assert!(tasks < 200, "{tasks} tasks alive");
    assert!(started.await.unwrap().is_err());
}

/// A server that restarted no longer knows the session: calls under way open
/// one new session and are carried out, and so is a tool list.
#[tokio::test(flavor = "multi_thread")]
async fn manager_renews_a_lost_session() {
    let h = HttpFake::serve().await;
    let dir = Dir::new();
    let server = Server {
        name: "web".to_owned(),
        enabled: true,
        transport: mcp_types::Transport::Http,
        url: h.url.clone(),
        headers: BTreeMap::from([("X-Key".to_owned(), "secret".to_owned())]),
        ..Server::default()
    };
    let m = dir.manager(&[server], &SECOND);
    assert_eq!(tools(&m, "").await.0.len(), 4);
    for _ in 0..3 {
        h.stale.store(true, Ordering::SeqCst);
        let (a, b) = tokio::join!(
            run(&m, "", "web", "echo", "{}"),
            run(&m, "", "web", "echo", "{}")
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(state_of(&m, "web").state, State::Running);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_under_way_outlives_a_renewed_session() {
    let h = HttpFake::serve().await;
    let dir = Dir::new();
    let server = Server {
        name: "web".to_owned(),
        enabled: true,
        transport: mcp_types::Transport::Http,
        url: h.url.clone(),
        headers: BTreeMap::from([("X-Key".to_owned(), "secret".to_owned())]),
        ..Server::default()
    };
    let m = dir.manager(&[server], &SECOND);
    tools(&m, "").await;
    let other = m.clone();
    let slow = tokio::spawn(async move { run(&other, "", "web", "slow", "").await });
    while h.fake.slow.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    h.stale.store(true, Ordering::SeqCst);
    run(&m, "", "web", "echo", "{}").await.unwrap();
    assert!(!h.deleted.load(Ordering::SeqCst));
    // The tool answers once its stop is dropped.
    h.fake.slow.lock().unwrap().clear();
    slow.await.unwrap().unwrap();
    // The old connection closes once nothing uses it.
    let closed = async {
        while !h.deleted.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), closed)
        .await
        .unwrap();
}
