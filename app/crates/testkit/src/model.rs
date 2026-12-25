//! The scripted model: an OpenAI style endpoint on loopback that answers each
//! request with the next reply queued for it, and keeps what it was asked.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::wire::{Speech, Wire};

#[derive(Clone)]
pub enum Part {
    Think(String),
    Text(String),
    Call(String, Value),
    Pause(u64),
    /// Holds the reply until the gate is opened or the harness hangs up.
    Hold(String),
}

#[derive(Clone, Default)]
pub struct Reply {
    /// Every one of these has to be in the request.
    matches: Vec<String>,
    parts: Vec<Part>,
    status: Option<(u16, String)>,
    usage: Option<(i64, i64, i64)>,
}

pub fn reply() -> Reply {
    Reply::default()
}

pub fn text(s: &str) -> Reply {
    reply().text(s)
}

pub fn call(name: &str, args: Value) -> Reply {
    reply().call(name, args)
}

impl Reply {
    pub fn when(mut self, holds: &str) -> Self {
        self.matches.push(holds.into());
        self
    }
    pub fn think(mut self, s: &str) -> Self {
        self.parts.push(Part::Think(s.into()));
        self
    }
    /// Text in the pieces a model sends it in.
    pub fn text(mut self, s: &str) -> Self {
        let chars: Vec<char> = s.chars().collect();
        for piece in chars.chunks(12) {
            self.parts.push(Part::Text(piece.iter().collect()));
        }
        self
    }
    /// Text that takes about `ms` to arrive.
    pub fn slow(mut self, s: &str, ms: u64) -> Self {
        let chars: Vec<char> = s.chars().collect();
        let pieces: Vec<&[char]> = chars.chunks(12).collect();
        let each = ms / pieces.len().max(1) as u64;
        for piece in pieces {
            self.parts.push(Part::Text(piece.iter().collect()));
            self.parts.push(Part::Pause(each));
        }
        self
    }
    pub fn call(mut self, name: &str, args: Value) -> Self {
        self.parts.push(Part::Call(name.into(), args));
        self
    }
    pub fn hold(mut self, gate: &str) -> Self {
        self.parts.push(Part::Hold(gate.into()));
        self
    }
    pub fn status(mut self, code: u16, body: &str) -> Self {
        self.status = Some((code, body.into()));
        self
    }
    pub fn usage(mut self, prompt: i64, completion: i64, cached: i64) -> Self {
        self.usage = Some((prompt, completion, cached));
        self
    }
}

#[derive(Default)]
struct Held {
    queue: Vec<Reply>,
    /// The body of every turn, compaction and draft, without title requests.
    asked: Vec<String>,
    lines: Vec<String>,
    titles: HashMap<String, String>,
    open: HashSet<String>,
    calls: usize,
    dropped: usize,
    no_search: bool,
    /// Where the last turn's request went.
    path: String,
    /// The name Basalt was given for the reply it is sending.
    request: String,
    /// The answer to a request nobody scripted, which is a problem without one.
    otherwise: Option<Reply>,
    problems: Vec<String>,
}

#[derive(Clone)]
pub struct Model {
    pub url: String,
    held: Arc<Mutex<Held>>,
}

impl Model {
    pub fn start() -> Model {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let model = Model {
            url: format!("http://{}", listener.local_addr().expect("an address")),
            held: Arc::default(),
        };
        let serving = model.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let model = serving.clone();
                std::thread::spawn(move || {
                    let _ = model.answer(stream);
                });
            }
        });
        model
    }

    pub fn queue(&self, replies: impl IntoIterator<Item = Reply>) {
        self.held.lock().unwrap().queue.extend(replies);
    }

    /// The title given to a session whose first message holds `word`.
    pub fn title(&self, word: &str, title: &str) {
        let mut held = self.held.lock().unwrap();
        held.titles.insert(word.into(), title.into());
    }

    pub fn open(&self, gate: &str) {
        self.held.lock().unwrap().open.insert(gate.into());
    }

    pub fn otherwise(&self, reply: Option<Reply>) {
        self.held.lock().unwrap().otherwise = reply;
    }

    /// How many request lines held `what`, such as `POST /search`.
    pub fn lines(&self, what: &str) -> usize {
        let held = self.held.lock().unwrap();
        held.lines.iter().filter(|l| l.contains(what)).count()
    }

    pub fn asked(&self) -> usize {
        self.held.lock().unwrap().asked.len()
    }

    pub fn last(&self) -> String {
        let held = self.held.lock().unwrap();
        held.asked.last().cloned().unwrap_or_default()
    }

    /// Whether a search is answered with an error.
    pub fn refuse_search(&self, refuse: bool) {
        self.held.lock().unwrap().no_search = refuse;
    }

    pub fn path(&self) -> String {
        self.held.lock().unwrap().path.clone()
    }

    /// Whether any request held `text`.
    pub fn heard(&self, text: &str) -> bool {
        let held = self.held.lock().unwrap();
        held.asked.iter().any(|b| b.contains(text))
    }

    /// Drops the replies still queued, for a turn that was cut before it asked.
    pub fn forget(&self) {
        self.held.lock().unwrap().queue.clear();
    }

    /// Takes back what was noted about requests nobody scripted.
    pub fn excuse(&self) {
        self.held.lock().unwrap().problems.clear();
    }

    pub fn dropped(&self) -> usize {
        self.held.lock().unwrap().dropped
    }

    /// What went wrong on this side: requests nobody scripted, and replies
    /// nobody asked for.
    pub fn problems(&self) -> Vec<String> {
        let held = self.held.lock().unwrap();
        let mut all = held.problems.clone();
        for left in &held.queue {
            let what = left.parts.first().map(|p| match p {
                Part::Text(s) | Part::Think(s) => s.clone(),
                Part::Call(name, _) => name.clone(),
                _ => String::new(),
            });
            all.push(format!("A reply was never asked for: {what:?}"));
        }
        // A read that names a model loads it unless it says not to.
        for line in &held.lines {
            if line.starts_with("GET")
                && line.contains("model=")
                && !line.contains("autoload=false")
            {
                all.push(format!("A read could load a model: {line}"));
            }
        }
        all
    }

    fn pick(&self, body: &str) -> Reply {
        let mut held = self.held.lock().unwrap();
        if body.contains("Give the task quoted below") {
            let title = held.titles.iter().find(|(word, _)| body.contains(*word));
            let title = title.map_or("A plain title".into(), |(_, t)| t.clone());
            return text(&title);
        }
        held.asked.push(body.to_owned());
        let at = held
            .queue
            .iter()
            .position(|r| !r.matches.is_empty() && r.matches.iter().all(|m| body.contains(m)))
            .or_else(|| held.queue.iter().position(|r| r.matches.is_empty()));
        match at {
            Some(i) => held.queue.remove(i),
            None if held.otherwise.is_some() => held.otherwise.clone().expect("a reply"),
            None => {
                let tail: String = body.chars().rev().take(300).collect();
                let tail: String = tail.chars().rev().collect();
                held.problems
                    .push(format!("A request had no reply: {tail}"));
                reply().status(400, r#"{"error":{"message":"No reply was scripted"}}"#)
            }
        }
    }

    fn answer(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first = String::new();
        if reader.read_line(&mut first)? == 0 {
            return Ok(());
        }
        let mut length = 0;
        let mut request = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                match name.to_ascii_lowercase().as_str() {
                    "content-length" => length = value.trim().parse().unwrap_or(0),
                    "x-client-request-id" => request = value.trim().to_owned(),
                    _ => {}
                }
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let body = String::from_utf8_lossy(&body).into_owned();
        let line = first.trim().trim_end_matches(" HTTP/1.1").to_owned();
        self.held.lock().unwrap().lines.push(line.clone());
        // This is also the harness's proxy, which only another host would use.
        if line.starts_with("CONNECT") || line.contains(" http") {
            let what = format!("The harness tried to reach another host: {line}");
            self.held.lock().unwrap().problems.push(what);
            return plain(&mut stream, 502, "{}");
        }
        let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
        if line.starts_with("GET") {
            let found = if line.contains("/props") {
                let mut props = json!({"default_generation_settings": {"n_ctx": 32768}, "total_slots": 4,
                    "model_alias": "test-model", "modalities": {"vision": true},
                    "chat_template_caps": {"supports_tool_calls": true, "supports_system_role": true,
                        "supports_reasoning_effort": true, "supports_preserve_reasoning": true}});
                if path.starts_with("/basalt") {
                    props["modalities"]["video"] = json!(true);
                    props["basalt"] = json!({"version": "0.3.3", "capabilities": ["answer_now", "documents", "video"]});
                }
                Some(props)
            } else if path.starts_with("/anthropic/v1/models") {
                let one = json!({"type": "model", "id": "test-model", "display_name": "Test",
                    "max_input_tokens": 32768, "max_tokens": 4096,
                    "capabilities": {"image_input": {"supported": true}}});
                let list = json!({"data": [one], "has_more": false, "last_id": "test-model"});
                Some(if path.contains("/models/") { one } else { list })
            } else if line.contains("/models") {
                Some(json!({"object": "list", "data": [
                    {"id": "test-model", "object": "model", "context_length": 32768, "status": {"value": "loaded"}},
                    {"id": "other-model", "object": "model", "context_length": 32768, "status": {"value": "loaded"}}]}))
            } else {
                None
            };
            let status = if found.is_some() { 200 } else { 404 };
            return plain(&mut stream, status, &found.unwrap_or(json!({})).to_string());
        }
        if line.contains("/search") {
            if self.held.lock().unwrap().no_search {
                return plain(&mut stream, 500, r#"{"error":"The nest is full"}"#);
            }
            let hits = json!({"results": [{"title": "Heron facts", "url": "https://example.test/heron",
                "highlights": ["Herons wade."], "publishedDate": "2025-01-02"}]});
            return plain(&mut stream, 200, &hits.to_string());
        }
        if path.ends_with("/answer_now") {
            let mut held = self.held.lock().unwrap();
            let known = !held.request.is_empty() && body.contains(&held.request);
            if known {
                held.open.insert("answer now".into());
            }
            drop(held);
            let status = if known { 200 } else { 404 };
            return plain(&mut stream, status, "{}");
        }
        let picked = self.pick(&body);
        if !body.contains("Give the task quoted below") {
            let mut held = self.held.lock().unwrap();
            (held.path, held.request) = (path.clone(), request);
        }
        if let Some((status, body)) = &picked.status {
            return plain(&mut stream, *status, body);
        }
        self.stream(stream, picked, Speech::at(&path))
    }

    fn stream(&self, mut out: TcpStream, reply: Reply, speech: Speech) -> std::io::Result<()> {
        out.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )?;
        let (prompt, completion, cached) = reply.usage.unwrap_or((1200, 40, 0));
        let mut wire = Wire::new(speech);
        out.write_all(wire.begin(prompt, cached).as_bytes())?;
        for part in &reply.parts {
            let sent = match part {
                Part::Think(s) => out.write_all(wire.think(s).as_bytes()),
                Part::Text(s) => out.write_all(wire.text(s).as_bytes()),
                Part::Pause(ms) => {
                    std::thread::sleep(Duration::from_millis(*ms));
                    Ok(())
                }
                Part::Hold(gate) => {
                    if !self.wait(&mut out, gate)? {
                        self.held.lock().unwrap().dropped += 1;
                        return Ok(());
                    }
                    Ok(())
                }
                Part::Call(name, args) => {
                    let id = {
                        let mut held = self.held.lock().unwrap();
                        held.calls += 1;
                        format!("call_{:03}", held.calls)
                    };
                    let args: Vec<char> = args.to_string().chars().collect();
                    // About 20 pieces with a pause each, so a view sees the call grow.
                    let size = args.len().div_ceil(20).max(12);
                    let args: Vec<String> = args.chunks(size).map(|c| c.iter().collect()).collect();
                    let events = wire.call(&id, name, &args);
                    events.split_inclusive("\n\n").try_for_each(|event| {
                        out.write_all(event.as_bytes())?;
                        std::thread::sleep(Duration::from_millis(15));
                        Ok(())
                    })
                }
            };
            if sent.is_err() {
                self.held.lock().unwrap().dropped += 1;
                return Ok(());
            }
        }
        out.write_all(wire.end(prompt, completion, cached).as_bytes())
    }

    /// False when the harness hung up first.
    fn wait(&self, out: &mut TcpStream, gate: &str) -> std::io::Result<bool> {
        out.set_nonblocking(true)?;
        loop {
            if self.held.lock().unwrap().open.contains(gate) {
                out.set_nonblocking(false)?;
                return Ok(true);
            }
            match out.peek(&mut [0]) {
                Ok(0) => return Ok(false),
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return Ok(false),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

fn plain(out: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
