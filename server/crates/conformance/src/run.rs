//! One run of a scenario: the folders, the server under test, the calls made to
//! it and the events it sends.

use crate::fake::Fake;
use crate::http;
use crate::mcp::js;
use crate::prove::Mutation;
use crate::reply::Reply;
use crate::scenarios::Scenario;
use base64::{Engine, prelude::BASE64_STANDARD};
use gostd::Time;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const WAIT_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Event {
    pub kind: String,
    pub data: String,
}

/// What has been seen of the server, shared with the threads that read it.
#[derive(Default)]
pub struct Log {
    pub api: Vec<Vec<u8>>,
    pub events: HashMap<String, Vec<Event>>,
    pub order: Vec<String>,
    pub global: Vec<String>,
    last: Option<Instant>,
    vars: HashMap<String, String>,
    errors: Vec<String>,
}

/// Where the events of one stream are put.
#[derive(Clone)]
pub enum Sink {
    /// A session's events, noting the ids later steps answer with.
    Session(String),
    /// A second reading of a session's events.
    Again(String),
    Global,
}

enum Server {
    Ready(String),
    Gone(ExitStatus),
}

struct Process {
    pid: i32,
    said: Receiver<Server>,
    stderr: Arc<Mutex<Vec<u8>>>,
}

pub struct Run<'a> {
    pub scenario: &'a Scenario,
    server: &'a Path,
    pub mutation: Option<&'a Mutation>,
    pub root: PathBuf,
    pub home: PathBuf,
    pub project: PathBuf,
    pub fake: Fake,
    pub config: Value,
    pub token: String,
    pub listen: String,
    process: Option<Process>,
    log: Arc<Mutex<Log>>,
    streams: Mutex<Vec<(TcpStream, JoinHandle<()>)>>,
    /// The current session.
    pub session: String,
    /// Leaves the files out of the recording.
    pub no_state: bool,
    pub began: Time,
}

/// Makes the folder of one run, under CONFORMANCE_TMP or /tmp. Every root has
/// the same length, so sizes and estimates that include a path do not change
/// between runs or between machines.
fn new_root() -> Result<PathBuf, String> {
    const LENGTH: usize = 40;
    let base = std::env::var("CONFORMANCE_TMP").unwrap_or_default();
    let mut base = PathBuf::from(if base.is_empty() { "/tmp".into() } else { base });
    if let Ok(real) = base.canonicalize() {
        base = real;
    }
    let length = base.as_os_str().len();
    if length + 7 > LENGTH {
        return Err(format!(
            "{} is too long to hold the run folders: set CONFORMANCE_TMP to a path of {} characters or fewer",
            base.display(),
            LENGTH - 7
        ));
    }
    let mut failure = String::new();
    for _ in 0..100 {
        let number = u64::from_le_bytes(gostd::random()) >> 1;
        let name = format!("q{number:039}");
        let root = base.join(&name[name.len() - (LENGTH - length - 1)..]);
        match fs::create_dir(&root) {
            Ok(()) => return Ok(root),
            Err(e) => failure = e.to_string(),
        }
    }
    Err(failure)
}

/// One config.json agent pointing at the fake.
pub fn agent_config(id: &str, name: &str, url: &str, protocol: &str) -> Value {
    json!({"id": id, "name": name, "enabled": true, "url": url, "key": "sk-fake",
        "protocol": protocol, "model": "test-model"})
}

/// How a process ended, in Go's words.
fn ended(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit status {code}"),
        (None, Some(libc::SIGINT)) => "signal: interrupt".into(),
        (None, Some(libc::SIGKILL)) => "signal: killed".into(),
        (None, Some(libc::SIGTERM)) => "signal: terminated".into(),
        (None, signal) => format!("signal: {}", signal.unwrap_or_default()),
    }
}

/// The exit of a process as a recording writes it.
pub fn exit_text(status: ExitStatus) -> String {
    if status.success() {
        "(exit 0)".into()
    } else {
        format!("({})", ended(status))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Fills {name} from the run's variables.
fn expand(vars: &HashMap<String, String>, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out += &rest[..open];
        rest = &rest[open..];
        let name_end = rest[1..]
            .find(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != '_')
            .map_or(rest.len(), |i| i + 1);
        let value = rest[name_end..]
            .starts_with('}')
            .then(|| vars.get(&rest[1..name_end]))
            .flatten();
        match value {
            Some(v) => {
                out += v;
                rest = &rest[name_end + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Keeps the ids later steps answer with.
fn note(vars: &mut HashMap<String, String>, event: &Event) {
    let data: Value = serde_json::from_str(&event.data).unwrap_or_default();
    let (name, value) = match event.kind.as_str() {
        "permission" => ("perm", &data["id"]),
        "question" => ("q", &data["ask"]),
        "queued" if data["steers"][0].is_object() => ("steer", &data["steers"][0]["id"]),
        "tool_start" => ("call", &data["id"]),
        "proc_start" => ("proc", &data["id"]),
        "child" if data["session"].is_string() => ("child", &data["session"]),
        _ => return,
    };
    vars.insert(name.into(), value.as_str().unwrap_or_default().into());
}

impl<'a> Run<'a> {
    pub fn new(
        scenario: &'a Scenario,
        server: &'a Path,
        rt: &Handle,
        mutation: Option<&'a Mutation>,
    ) -> Result<Run<'a>, String> {
        let root = new_root()?;
        let (home, project) = (root.join("home"), root.join("project"));
        for dir in [&home, &project, &root.join("user")] {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let protocol = scenario.protocol;
        let fake = Fake::start(rt, protocol).map_err(|e| e.to_string())?;
        let own = std::env::current_exe().map_err(|e| e.to_string())?;
        let config = json!({
            "listen": "127.0.0.1:8137",
            "agents": [agent_config("agt_aaaaaaaaaaaaaaaa", "Main", &fake.url, protocol)],
            "agent": "agt_aaaaaaaaaaaaaaaa",
            "projects": [project.display().to_string()],
            "shell": "/bin/sh",
        });
        let run = Run {
            scenario,
            server,
            mutation,
            config,
            token: "conformance-token".into(),
            listen: String::new(),
            process: None,
            log: Arc::default(),
            streams: Mutex::default(),
            session: String::new(),
            no_state: false,
            began: Time::now_utc(),
            fake,
            root,
            home,
            project,
        };
        run.set("model", &run.fake.url);
        run.set("project", &run.project.display().to_string());
        run.set("root", &run.root.display().to_string());
        run.set("home", &run.home.display().to_string());
        run.set("self", &own.display().to_string());
        Ok(run)
    }

    pub fn log(&self) -> MutexGuard<'_, Log> {
        lock(&self.log)
    }

    pub fn fail(&self, message: impl Into<String>) {
        self.log().errors.push(message.into());
    }

    pub fn errors(&self) -> Vec<String> {
        self.log().errors.clone()
    }

    pub fn set(&self, name: &str, value: &str) {
        self.log().vars.insert(name.into(), value.into());
    }

    pub fn var(&self, name: &str) -> String {
        self.log().vars.get(name).cloned().unwrap_or_default()
    }

    pub fn expand(&self, text: &str) -> String {
        expand(&self.log().vars, text)
    }

    pub fn agent(&mut self) -> &mut Value {
        &mut self.config["agents"][0]
    }

    /// Writes a file under the root; a relative path is under the project.
    pub fn file(&self, path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
        let path = self.project.join(path);
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            std::io::Write::write_all(&mut file, content.as_ref())
        };
        if let Err(e) = write() {
            self.fail(format!("write {}: {e}", path.display()));
        }
    }

    /// Writes a shell script and makes it the configured shell.
    pub fn shell(&mut self, name: &str, script: &str) {
        let path = self.root.join(name);
        self.file(&path, script);
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
        self.config["shell"] = json!(path.display().to_string());
    }

    /// A command with the environment the server under test is given.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let date = "2020-01-01T00:00:00Z";
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("user"))
            .env("TMPDIR", &self.root)
            .envs([("TZ", "UTC"), ("LANG", "C")])
            .env("QUECTO_HARNESS_HOME", &self.home)
            .envs([
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ])
            .envs([
                ("GIT_AUTHOR_NAME", "Fixture"),
                ("GIT_COMMITTER_NAME", "Fixture"),
            ])
            .envs([
                ("GIT_AUTHOR_EMAIL", "fixture@example.test"),
                ("GIT_COMMITTER_EMAIL", "fixture@example.test"),
            ])
            .envs([("GIT_AUTHOR_DATE", date), ("GIT_COMMITTER_DATE", date)])
            // Git's message outside a repository depends on where the folder is mounted.
            .env(
                "GIT_CEILING_DIRECTORIES",
                self.root.parent().unwrap_or(&self.root),
            )
            .stdin(Stdio::null());
        cmd
    }

    pub fn server_command(&self) -> Command {
        self.command(self.server)
    }

    /// Runs the server under test and waits for the address it prints.
    pub fn start(&mut self) {
        if !self.home.join("config.json").exists() {
            let config = gojson::to_string_pretty(&self.config).expect("a valid config");
            self.file(self.home.join("config.json"), config + "\n");
            self.file(self.home.join("token"), format!("{}\n", self.token));
        }
        // The server prints the address it was given, so a free port is chosen here.
        if self.listen.is_empty() {
            match TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()) {
                Ok(addr) => self.listen = addr.to_string(),
                Err(e) => return self.fail(format!("start: {e}")),
            }
        }
        let mut cmd = self.server_command();
        cmd.args(["--listen", &self.listen, "--no-open", "--home"])
            .arg(&self.home)
            .current_dir(&self.root)
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return self.fail(format!("start: {e}")),
        };
        let (tx, said) = channel();
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let pid = child.id() as i32;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let copy = stderr.clone();
        let errors = thread::spawn(move || {
            let mut chunk = [0; 4096];
            let Some(mut err) = err else { return };
            while let Ok(n @ 1..) = err.read(&mut chunk) {
                lock(&copy).extend(&chunk[..n]);
            }
        });
        thread::spawn(move || {
            let url = regex::Regex::new(r"http://(127\.0\.0\.1:\d+)/\?token=").expect("a pattern");
            for line in out
                .into_iter()
                .flat_map(|o| BufReader::new(o).lines())
                .map_while(Result::ok)
            {
                if let Some(found) = url.captures(&line) {
                    let _ = tx.send(Server::Ready(found[1].to_owned()));
                }
            }
            let _ = errors.join();
            if let Ok(status) = child.wait() {
                let _ = tx.send(Server::Gone(status));
            }
        });
        let first = said.recv_timeout(WAIT_LIMIT);
        let stderr_text = || String::from_utf8_lossy(&lock(&stderr)).into_owned();
        match first {
            Ok(Server::Ready(addr)) => self.set("server", &format!("http://{addr}")),
            Ok(Server::Gone(status)) => {
                // Another program may take the port between the choice and the bind.
                if self.var("server").is_empty() && stderr_text().contains("address already in use")
                {
                    self.listen.clear();
                    return self.start();
                }
                let how = ended(status);
                return self.fail(format!("the server exited: {how}: {}", stderr_text()));
            }
            Err(_) => {
                // SAFETY: the process was started here and has not been waited for.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                return self.fail(format!("the server printed no address: {}", stderr_text()));
            }
        }
        self.process = Some(Process { pid, said, stderr });
        self.stream("/api/events/sessions", Sink::Global);
        self.settle();
    }

    /// Ends the server the way asked and waits for it.
    pub fn stop(&mut self, signal: i32) {
        let Some(process) = self.process.take() else {
            return;
        };
        // Nothing the server says once it is signalled is recorded.
        for (socket, reader) in lock(&self.streams).drain(..) {
            let _ = socket.shutdown(Shutdown::Both);
            let _ = reader.join();
        }
        // SAFETY: the process was started here; its waiter has not reported it.
        unsafe { libc::kill(process.pid, signal) };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match process.said.recv_timeout(left) {
                Ok(Server::Ready(_)) => continue,
                Ok(Server::Gone(status)) => {
                    if signal != libc::SIGKILL && !status.success() {
                        let stderr = String::from_utf8_lossy(&lock(&process.stderr)).into_owned();
                        self.fail(format!(
                            "the server ended badly: {}: {stderr}",
                            ended(status)
                        ));
                    }
                }
                Err(_) => {
                    self.fail("the server did not stop");
                    // SAFETY: as above.
                    unsafe { libc::kill(process.pid, libc::SIGKILL) };
                    let _ = process.said.recv();
                }
            }
            return;
        }
    }

    /// Stops the server with a signal and starts it on the same state.
    pub fn restart(&mut self, signal: i32) {
        self.stop(signal);
        thread::sleep(Duration::from_millis(50));
        if let Some(m) = self.mutation {
            m.while_down(&self.home);
        }
        self.start();
    }

    fn send_request(
        &self,
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
        timeout: Option<Duration>,
        open: impl FnOnce(TcpStream),
    ) -> std::io::Result<http::Reply> {
        let bearer = format!("Bearer {}", self.token);
        let mut all = vec![("Authorization", bearer.as_str())];
        for (name, value) in headers {
            all.retain(|(n, _)| n != name);
            all.push((name, value));
        }
        let server = self.var("server").replacen("http://", "", 1);
        http::send(&server, method, path, &all, body.as_bytes(), timeout, open)
    }

    /// A call that is not recorded.
    pub fn fetch(&self, method: &str, path: &str, body: &str) -> (u16, Vec<u8>) {
        match self.answer(method, path, body, &[]) {
            Some((reply, body)) => (reply.status, body),
            None => (0, Vec::new()),
        }
    }

    fn answer(
        &self,
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Option<(http::Reply, Vec<u8>)> {
        let sent = self.send_request(
            method,
            &self.expand(path),
            &self.expand(body),
            headers,
            Some(WAIT_LIMIT),
            |_| {},
        );
        match sent {
            Ok(mut reply) => {
                let mut body = Vec::new();
                let _ = reply.body.read_to_end(&mut body);
                Some((reply, body))
            }
            Err(e) => {
                self.fail(format!("{method} {path}: {e}"));
                None
            }
        }
    }

    /// Records one request and its answer. The headers given are sent with it.
    pub fn call_with(
        &self,
        method: &str,
        path: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Vec<u8> {
        // Filled once: an event arriving with the answer may change a variable.
        let (path, body) = (self.expand(path), self.expand(body));
        let headers: Vec<(&str, String)> =
            headers.iter().map(|(n, v)| (*n, self.expand(v))).collect();
        let sent: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
        let answer = self.answer(method, &path, &body, &sent);
        let mut line = format!("> {method} {path}");
        for (name, value) in &sent {
            line += &format!(" [{name}: {value}]");
        }
        if !body.is_empty() {
            line += &format!(" {body}");
        }
        let (status, reply, mut got) = match answer {
            Some((reply, got)) => (reply.status, Some(reply), got),
            None => (0, None, Vec::new()),
        };
        line += &format!("\n< {status}");
        let header = |name| reply.as_ref().map_or("", |r| r.header(name));
        for name in [
            "Content-Type",
            "Content-Disposition",
            "Location",
            "Content-Security-Policy",
            "X-Content-Type-Options",
        ] {
            let value = header(name);
            if !value.is_empty() && (name == "Content-Type" || status < 400) {
                line += &format!(" [{name}: {value}]");
            }
        }
        let mut line = line.into_bytes();
        if header("Content-Type").starts_with("text/html") {
            line.extend(b" (page)");
        } else if !got.is_empty() {
            let end = got.iter().rposition(|b| *b != b'\n').map_or(0, |i| i + 1);
            line.push(b' ');
            line.extend(&got[..end]);
        }
        if let Some(m) = self.mutation {
            m.output(&mut line);
            m.output(&mut got);
        }
        self.record(line);
        got
    }

    pub fn call(&self, method: &str, path: &str, body: &str) -> Vec<u8> {
        self.call_with(method, path, body, &[])
    }

    /// A call answered in JSON, or null.
    pub fn call_json(&self, method: &str, path: &str, body: &str) -> Value {
        serde_json::from_slice(&self.call(method, path, body)).unwrap_or_default()
    }

    /// Calls written as "METHOD path body".
    pub fn calls(&self, specs: &[&str]) {
        for spec in specs {
            let mut parts = spec.splitn(3, ' ');
            let mut part = || parts.next().unwrap_or_default();
            let (method, path, body) = (part(), part(), part());
            self.call(method, path, body);
        }
    }

    /// Adds a line to the recording.
    pub fn record(&self, line: impl Into<Vec<u8>>) {
        self.log().api.push(line.into());
    }

    pub fn entries(&self) {
        self.call("GET", "/api/sessions/{s}", "");
    }

    /// The saved session as served now.
    fn saved(&self, id: &str) -> Vec<u8> {
        self.fetch("GET", &format!("/api/sessions/{id}"), "").1
    }

    /// Creates a session, makes it current and follows its events.
    pub fn session(&mut self) {
        let reply = self.call("POST", "/api/sessions", r#"{"project":"{project}"}"#);
        let value: Value = serde_json::from_slice(&reply).unwrap_or_default();
        match value["id"].as_str() {
            Some(id) if !id.is_empty() => self.follow(id),
            _ => self.fail(format!(
                "no session was created: {}",
                String::from_utf8_lossy(&reply)
            )),
        }
    }

    /// Makes a session current and records its events from the start.
    pub fn follow(&mut self, id: &str) {
        self.session = id.into();
        self.set("s", id);
        {
            let mut log = self.log();
            if !log.order.iter().any(|o| o == id) {
                log.order.push(id.into());
                let name = format!("s{}", log.order.len());
                log.vars.insert(name, id.into());
            }
            log.events.insert(id.into(), Vec::new());
        }
        self.stream(
            &format!("/api/events?from=0&session={id}"),
            Sink::Session(id.into()),
        );
    }

    /// Reads an event stream on a thread of its own until the server is stopped.
    pub fn stream(&self, path: &str, sink: Sink) {
        let mut socket = None;
        let sent = self.send_request("GET", path, "", &[], None, |s| socket = Some(s));
        let reply = match sent {
            Ok(reply) if reply.status == 200 => reply,
            Ok(reply) => return self.fail(format!("events: status {}", reply.status)),
            Err(e) => return self.fail(format!("events: {e}")),
        };
        let Some(socket) = socket else { return };
        let log = self.log.clone();
        let mutation = self.mutation.cloned();
        let reader = thread::spawn(move || {
            let mut lines = BufReader::new(reply.body);
            let (mut kind, mut data) = (String::new(), String::new());
            let mut line = Vec::new();
            loop {
                line.clear();
                if lines.read_until(b'\n', &mut line).is_err() || line.pop() != Some(b'\n') {
                    return;
                }
                if let Some(rest) = line.strip_prefix(b"event: ") {
                    kind = String::from_utf8_lossy(rest).into_owned();
                } else if let Some(rest) = line.strip_prefix(b"data: ") {
                    data = String::from_utf8_lossy(rest).into_owned();
                } else if line.is_empty() && !kind.is_empty() {
                    let mut event = Event {
                        kind: std::mem::take(&mut kind),
                        data: std::mem::take(&mut data),
                    };
                    if let Some(m) = &mutation
                        && !m.event(&mut event)
                    {
                        continue;
                    }
                    let mut log = lock(&log);
                    match &sink {
                        Sink::Global => log.global.push(format!("{} {}", event.kind, event.data)),
                        Sink::Session(id) => {
                            note(&mut log.vars, &event);
                            log.events.entry(id.clone()).or_default().push(event);
                        }
                        Sink::Again(id) => log.events.entry(id.clone()).or_default().push(event),
                    }
                    log.last = Some(Instant::now());
                }
            }
        });
        lock(&self.streams).push((socket, reader));
    }

    /// The current session's events of a type.
    pub fn events(&self, kind: &str) -> Vec<Value> {
        let log = self.log();
        let all = log.events.get(&self.session).into_iter().flatten();
        all.filter(|e| e.kind == kind)
            .map(|e| serde_json::from_str(&e.data).unwrap_or_default())
            .collect()
    }

    /// How many events of a type holding text the current session has had.
    pub fn count(&self, kind: &str, holding: &str) -> usize {
        let holding = self.expand(holding);
        let log = self.log();
        let all = log.events.get(&self.session).into_iter().flatten();
        all.filter(|e| e.kind == kind && e.data.contains(&holding))
            .count()
    }

    pub fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT_LIMIT;
        while !done() {
            if Instant::now() > deadline {
                return self.fail(format!("timed out waiting for {what}"));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Blocks until the current session has had n events of a type holding text.
    pub fn wait(&self, kind: &str, holding: &str, n: usize) {
        self.until(&format!("{n} {kind} events holding {holding:?}"), || {
            self.count(kind, holding) >= n
        });
    }

    /// Blocks until the fake has had n generation requests.
    pub fn requests(&self, n: usize) {
        self.until(&format!("{n} model requests"), || {
            self.fake.state().posts.len() >= n
        });
    }

    /// Waits until neither side has said anything for a while.
    pub fn settle(&self) {
        self.quiet(250);
    }

    pub fn quiet(&self, millis: u64) {
        let span = Duration::from_millis(millis);
        let start = Instant::now();
        self.until("quiet", || {
            let model = self.fake.state().last;
            let event = self.log().last;
            start.elapsed() >= span && [model, event].iter().flatten().all(|t| t.elapsed() >= span)
        });
    }

    /// The number of finished turns, taken before starting one. A turn that
    /// fails or is stopped reaches idle after saying so.
    pub fn ends(&self) -> usize {
        self.count("status", r#""state":"idle""#)
    }

    /// Posts a message without waiting for the turn.
    pub fn send(&self, text: &str) {
        self.call(
            "POST",
            "/api/sessions/{s}/message",
            &js(&json!({"text": text})),
        );
    }

    /// Posts a message and waits for the turn to end.
    pub fn say(&self, text: &str) {
        let n = self.ends();
        self.send(text);
        self.ended(n);
    }

    /// Waits for a turn to finish after the first n.
    pub fn ended(&self, n: usize) {
        self.until("the turn to end", || self.ends() > n);
        self.settle();
    }

    /// Waits for an event of a kind or the end of the turn after the first n,
    /// and says whether the turn goes on.
    pub fn until_or_end(&self, what: &str, n: usize, ready: impl Fn() -> bool) -> bool {
        self.until(what, || ready() || self.ends() > n);
        self.ends() <= n
    }

    /// Sends a message to a running turn and waits until it is listed.
    pub fn enqueue(&self, text: &str) {
        let listed = format!(r#""text":"{text}""#);
        let n = self.count("queued", &listed);
        self.send(text);
        self.wait("queued", &listed, n + 1);
    }

    /// Posts a message body and waits for the turn when it was taken.
    pub fn message(&self, body: Value) {
        let n = self.ends();
        let reply = self.call_json("POST", "/api/sessions/{s}/message", &js(&body));
        if reply.get("seq").is_some() {
            self.ended(n);
        }
    }

    /// The entry number of the newest message from the user.
    pub fn last_user(&self) -> i64 {
        let saved: Value = serde_json::from_slice(&self.saved("{s}")).unwrap_or_default();
        let entries = saved["entries"].as_array().into_iter().flatten();
        let mut users = entries.filter(|e| e["kind"] == "user");
        users
            .next_back()
            .and_then(|e| e["seq"].as_i64())
            .unwrap_or_default()
    }

    /// Uploads bytes and returns the path the server saved them at.
    pub fn paste(&self, name: &str, data: &[u8]) -> String {
        let body = js(&json!({"name": name, "data": BASE64_STANDARD.encode(data)}));
        let reply = self.call_json("POST", "/api/fs/paste", &body);
        reply["path"].as_str().unwrap_or_default().to_owned()
    }

    /// Blocks until the current session says it has no turn.
    pub fn idle(&self) {
        self.until("an idle session", || {
            let saved: Value = serde_json::from_slice(&self.saved("{s}")).unwrap_or_default();
            saved["state"] == "idle"
        });
        self.settle();
    }

    /// Waits for a command that touches a file to have begun, so that stopping
    /// it finds a process and what it printed.
    pub fn started(&self, reply: &Reply) {
        if reply.calls.iter().any(|c| c.args.contains("touch started")) {
            self.until("the command to start", || {
                self.project.join("started").exists()
            });
        }
    }

    /// Waits until the subagent's session, as served, holds a text.
    pub fn child_holds(&self, text: &str) {
        let child = self.var("child");
        self.until(&format!("the subagent to hold {text}"), || {
            crate::fake::contains(&self.saved(&child), text.as_bytes())
        });
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        self.stop(libc::SIGKILL);
        self.fake.close();
        let _ = fs::remove_dir_all(&self.root);
    }
}
