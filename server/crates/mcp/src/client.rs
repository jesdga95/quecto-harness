//! One live connection to one server.

use crate::http::{Http, SESSION_EXPIRED, Until};
use crate::jsonrpc::{METHOD_NOT_FOUND, Message, RpcError};
use crate::stdio::{Log, Stdio};
use crate::{Error, Kind, http, stdio};
use gostd::{Raw, go_struct};
use mcp_types::Spec;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// The protocol version the client asks for. A server that answers with another
/// is accepted only when it is listed.
const LATEST_VERSION: &str = "2025-06-18";
const SUPPORTED: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Limits on what one server may hand the client.
const MAX_TOOLS: usize = 500;
const MAX_PAGES: usize = 50;

const EMPTY_SCHEMA: &str = r#"{"type":"object","properties":{}}"#;

type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// What the client says about itself, and where a server's notifications go.
/// `on_notify` runs on the read loop and must not block.
#[derive(Default)]
pub struct Options {
    pub version: String,
    pub on_notify: Option<Notify>,
    pub(crate) log: Option<Log>,
}

/// What a server said about itself when it started. Every field may be empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub protocol: String,
    pub instructions: String,
}

go_struct! {
    pub struct Initialized {
        pub protocol_version: Option<String> => "protocolVersion",
        pub server_info: Option<Named> => "serverInfo",
        pub instructions: Option<String> => "instructions",
    }
    pub struct Named {
        pub name: Option<String> => "name",
        pub version: Option<String> => "version",
    }
    pub struct Page {
        pub tools: Vec<Raw> => "tools",
        pub next_cursor: Option<String> => "nextCursor",
    }
    pub struct Entry {
        pub name: Option<String> => "name",
        pub title: Option<String> => "title",
        pub description: Option<String> => "description",
        pub input_schema: Raw => "inputSchema",
    }
    pub struct Called {
        pub content: Vec<Raw> => "content",
        pub structured: Raw => "structuredContent",
        pub is_error: Option<bool> => "isError",
    }
    /// One block of a tool result. Which fields are set depends on the kind:
    /// text, image, audio, resource_link or resource.
    pub struct Content {
        pub kind: String => "type",
        pub text: String => "text",
        pub data: String => "data",
        pub mime_type: String => "mimeType",
        pub uri: String => "uri",
        pub name: String => "name",
        pub resource: Option<ResourceContents> => "resource",
    }
    /// A resource embedded in a result, as text or as base64.
    pub struct ResourceContents {
        pub uri: String => "uri",
        pub mime_type: String => "mimeType",
        pub text: String => "text",
        pub blob: String => "blob",
    }
}

/// One tool as the server listed it, with its schema exactly as received.
#[derive(Debug, Clone, Serialize)]
pub struct Tool {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Arc<RawValue>,
}

/// What a tool call returned. An error flag is the tool failing, which is a
/// result and not a protocol error.
#[derive(Debug, Clone, Default)]
pub struct CallResult {
    pub content: Vec<Content>,
    pub structured: Raw,
    pub is_error: bool,
}

enum Transport {
    Stdio(Stdio),
    Http(Http),
}

impl Transport {
    async fn send(&self, until: &Until, frame: Vec<u8>) -> Result<(), Error> {
        match self {
            Transport::Stdio(t) => tokio::select! {
                sent = t.send(frame) => sent,
                e = until.expired() => Err(e),
            },
            Transport::Http(t) => t.send(until, frame).await,
        }
    }

    fn error(&self) -> Option<Error> {
        match self {
            Transport::Stdio(t) => t.error(),
            Transport::Http(t) => t.error(),
        }
    }

    async fn close(&self) {
        match self {
            Transport::Stdio(t) => t.close().await,
            Transport::Http(t) => t.close().await,
        }
    }
}

struct Shared {
    transport: Transport,
    pending: Mutex<HashMap<i64, oneshot::Sender<Message>>>,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Client {
    shared: Arc<Shared>,
    next: AtomicI64,
    done: CancellationToken,
    info: ServerInfo,
}

impl Client {
    /// Connects to a server and runs the initialize exchange. A server that
    /// does not finish it in time is stopped.
    pub async fn start(
        cancel: &CancellationToken,
        limit: Option<Duration>,
        spec: &Spec,
        options: Options,
    ) -> Result<Client, Error> {
        let (transport, frames) = match spec {
            Spec::Stdio(spec) => {
                let (t, frames) = stdio::start(spec, options.log.clone())?;
                (Transport::Stdio(t), frames)
            }
            Spec::Http(spec) => {
                let (t, frames) = http::start(spec)?;
                (Transport::Http(t), frames)
            }
        };
        let shared = Arc::new(Shared {
            transport,
            pending: Mutex::default(),
        });
        let done = CancellationToken::new();
        tokio::spawn(read_loop(
            shared.clone(),
            frames,
            done.clone(),
            options.on_notify,
        ));
        let mut client = Client {
            shared,
            next: AtomicI64::new(0),
            done,
            info: ServerInfo::default(),
        };
        let until = Until::new(cancel, limit);
        if let Err(e) = client.initialize(&until, &options.version).await {
            client.close().await;
            return Err(e);
        }
        Ok(client)
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    async fn initialize(&mut self, until: &Until, version: &str) -> Result<(), Error> {
        let version = if version.is_empty() { "dev" } else { version };
        let params = json!({
            "protocolVersion": LATEST_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "quecto-harness", "title": "Quecto Harness", "version": version},
        });
        let res: Initialized = self
            .call(until, "initialize", &params)
            .await
            .map_err(|e| e.within("initialize"))?;
        let Some(protocol) = res.protocol_version else {
            return Err(Error::other(
                "initialize: the server named no protocol version",
            ));
        };
        if !SUPPORTED.contains(&protocol.as_str()) {
            return Err(Error::other(format!(
                "initialize: the server speaks protocol {protocol} and the harness speaks {LATEST_VERSION}"
            )));
        }
        if let Some(server) = res.server_info {
            self.info.name = server.name.unwrap_or_default();
            self.info.version = server.version.unwrap_or_default();
        }
        self.info.instructions = res.instructions.unwrap_or_default();
        if let Transport::Http(t) = &self.shared.transport {
            t.set_version(&protocol);
        }
        self.info.protocol = protocol;
        let note = Message {
            method: "notifications/initialized".into(),
            ..Message::default()
        };
        send(&self.shared, until, note)
            .await
            .map_err(|e| e.within("initialize"))
    }

    /// Sends a request and waits for its answer. When the limit passes first
    /// the server is told the request is cancelled, and the call returns.
    async fn call<T: gostd::Field + Default>(
        &self,
        until: &Until,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, Error> {
        let raw = gojson::to_string(params)
            .and_then(RawValue::from_string)
            .map_err(|e| Error::other(e.to_string()))?;
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answered) = oneshot::channel();
        held(&self.shared.pending).insert(id, answer);
        let _forget = Forget(&self.shared, id);
        // Ends with this call, which closes a reply stream left open.
        let ended = until.cancel.child_token();
        let _ended = ended.clone().drop_guard();
        let reply = Until {
            cancel: ended,
            deadline: until.deadline,
        };
        let request = Message {
            id: RawValue::from_string(id.to_string())
                .map_err(|e| Error::other(e.to_string()))?
                .into(),
            method: method.into(),
            params: raw.into(),
            ..Message::default()
        };
        if let Err(e) = send(&self.shared, &reply, request).await {
            if e.message == SESSION_EXPIRED {
                return Err(Error::closed(SESSION_EXPIRED));
            }
            return Err(e);
        }
        let answer = tokio::select! {
            biased;
            Ok(m) = answered => m,
            () = self.done.cancelled() => return Err(self.closed_error()),
            e = until.expired() => {
                self.cancel_request(id, &e);
                return Err(e);
            }
        };
        if let Some(RpcError { code, message, .. }) = answer.error {
            let message = if message.is_empty() {
                format!("server error {code}")
            } else {
                format!("server error {code}: {message}")
            };
            return Err(Error {
                kind: Kind::Rpc(code),
                message,
            });
        }
        let invalid = || Error::other(format!("the server's answer to {method} is not valid"));
        if !answer.result.is_some() {
            return Err(invalid());
        }
        gostd::from_str(answer.result.get()).map_err(|_| invalid())
    }

    fn cancel_request(&self, id: i64, cause: &Error) {
        let reason = if cause.kind == Kind::Deadline {
            "timed out"
        } else {
            "cancelled"
        };
        let params = json!({"reason": reason, "requestId": id});
        let Ok(params) = gojson::to_string(&params).and_then(RawValue::from_string) else {
            return;
        };
        let note = Message {
            method: "notifications/cancelled".into(),
            params: params.into(),
            ..Message::default()
        };
        let shared = self.shared.clone();
        tokio::spawn(async move {
            let _ = send(&shared, &Until::after(Duration::from_secs(2)), note).await;
        });
    }

    fn closed_error(&self) -> Error {
        self.shared
            .transport
            .error()
            .unwrap_or_else(|| Error::closed(""))
    }

    /// Cancelled when the connection ends, for whatever reason.
    pub fn done(&self) -> CancellationToken {
        self.done.clone()
    }

    /// Why the connection ended, or None while it is open.
    pub fn error(&self) -> Option<Error> {
        self.done.is_cancelled().then(|| self.closed_error())
    }

    /// Ends the connection and waits for the read loop to finish.
    pub async fn close(&self) {
        self.shared.transport.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.done.cancelled()).await;
        self.done.cancel();
    }

    pub async fn ping(&self, cancel: &CancellationToken) -> Result<(), Error> {
        let until = Until::new(cancel, None);
        self.call::<Ignored>(&until, "ping", &json!({}))
            .await
            .map(drop)
    }

    /// Every page of the server's tools. A malformed entry is dropped and named
    /// in the notes rather than failing the list.
    pub async fn list_tools(
        &self,
        cancel: &CancellationToken,
        limit: Option<Duration>,
    ) -> Result<(Vec<Tool>, Vec<String>), Error> {
        let until = Until::new(cancel, limit);
        let mut tools = Vec::new();
        let mut notes = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let mut params = serde_json::Map::new();
            if !cursor.is_empty() {
                params.insert("cursor".into(), Value::String(cursor.clone()));
            }
            let page: Page = self
                .call(&until, "tools/list", &params)
                .await
                .map_err(|e| e.within("list tools"))?;
            for raw in &page.tools {
                let tool = match decode_tool(raw.get()) {
                    Ok(tool) => tool,
                    Err(note) => {
                        notes.push(note);
                        continue;
                    }
                };
                if seen.contains(&tool.name) {
                    notes.push(format!(
                        "tool {} was listed twice; the second was dropped",
                        gostd::quote(&tool.name)
                    ));
                    continue;
                }
                if tools.len() == MAX_TOOLS {
                    notes.push(format!(
                        "the server lists more than {MAX_TOOLS} tools; the rest were dropped"
                    ));
                    return Ok((tools, notes));
                }
                seen.insert(tool.name.clone());
                tools.push(tool);
            }
            match page.next_cursor {
                Some(next) if !next.is_empty() && next != cursor => cursor = next,
                _ => return Ok((tools, notes)),
            }
        }
        notes.push(format!(
            "the tool list ran past {MAX_PAGES} pages; the rest were dropped"
        ));
        Ok((tools, notes))
    }

    /// Runs one tool. The arguments are a JSON object, or empty for none.
    pub async fn call_tool(
        &self,
        cancel: &CancellationToken,
        limit: Option<Duration>,
        name: &str,
        args: &str,
    ) -> Result<CallResult, Error> {
        #[derive(Serialize)]
        struct Params<'a> {
            arguments: &'a RawValue,
            name: &'a str,
        }
        let args = args.trim();
        let args = if args.is_empty() || args == "null" {
            "{}"
        } else {
            args
        };
        let bad = || Error::other("the arguments are not a JSON object");
        let arguments: &RawValue = serde_json::from_str(args).map_err(|_| bad())?;
        if !arguments.get().starts_with('{') {
            return Err(bad());
        }
        let until = Until::new(cancel, limit);
        let params = Params { arguments, name };
        let res: Called = self.call(&until, "tools/call", &params).await?;
        let blocks = res.content.iter().filter_map(|raw| {
            gostd::from_str::<Content>(raw.get())
                .ok()
                .filter(|c| !c.kind.is_empty())
        });
        Ok(CallResult {
            content: blocks.collect(),
            structured: match res.structured.get() {
                "" | "null" => Raw::default(),
                _ => res.structured,
            },
            is_error: res.is_error == Some(true),
        })
    }
}

/// A result nothing is read from.
#[derive(Default)]
struct Ignored;

impl gostd::Field for Ignored {
    fn decode<'de, D: serde::Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        serde::de::Deserialize::deserialize(d).map(|_: serde::de::IgnoredAny| ())
    }
}

/// Takes a request out of the pending list when its call ends, however it ends.
struct Forget<'a>(&'a Shared, i64);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        held(&self.0.pending).remove(&self.1);
    }
}

async fn send(shared: &Shared, until: &Until, mut m: Message) -> Result<(), Error> {
    m.jsonrpc = "2.0".into();
    let frame = gojson::to_vec(&m).map_err(|e| Error::other(e.to_string()))?;
    shared.transport.send(until, frame).await
}

/// The most requests from one server being answered at once.
const ANSWERS: usize = 16;

/// Reads every frame until the connection ends. Responses go to the call
/// waiting on them, requests are answered, notifications are handed on.
async fn read_loop(
    shared: Arc<Shared>,
    mut frames: mpsc::Receiver<Message>,
    done: CancellationToken,
    notify: Option<Notify>,
) {
    let _end = done.clone().drop_guard();
    // A server that asks faster than it takes answers is left waiting.
    let answering = Arc::new(Semaphore::new(ANSWERS));
    loop {
        let m = tokio::select! {
            m = frames.recv() => match m {
                Some(m) => m,
                None => return,
            },
            () = done.cancelled() => return,
        };
        if m.is_response() {
            let id: Option<i64> = m.id.get().parse().ok();
            if let Some(answer) = id.and_then(|id| held(&shared.pending).remove(&id)) {
                let _ = answer.send(m);
            }
        } else if m.is_request() {
            let turn = tokio::select! {
                turn = answering.clone().acquire_owned() => turn,
                () = done.cancelled() => return,
            };
            let shared = shared.clone();
            tokio::spawn(async move {
                answer(shared, m).await;
                drop(turn);
            });
        } else if let Some(notify) = &notify {
            notify(&m.method);
        }
    }
}

/// Replies to a request from the server. The client offers nothing a server may
/// ask for, so ping alone has an answer.
async fn answer(shared: Arc<Shared>, m: Message) {
    let mut reply = Message {
        id: m.id,
        ..Message::default()
    };
    if m.method == "ping" {
        reply.result = RawValue::from_string("{}".into())
            .map(Raw::from)
            .unwrap_or_default();
    } else {
        reply.error = Some(RpcError {
            code: METHOD_NOT_FOUND,
            message: format!("method not found: {}", m.method),
            data: Raw::default(),
        });
    }
    let _ = send(&shared, &Until::after(Duration::from_secs(5)), reply).await;
}

/// One entry of a tool list, or the note that says why it was dropped.
fn decode_tool(raw: &str) -> Result<Tool, String> {
    let Ok(entry) = gostd::from_str::<Entry>(raw) else {
        return Err("a tool entry is not valid JSON and was dropped".into());
    };
    let Some(name) = entry.name.filter(|n| !n.is_empty()) else {
        return Err("a tool with no name was dropped".into());
    };
    let schema = match entry.input_schema.get() {
        "" | "null" => EMPTY_SCHEMA,
        s if s.starts_with('{') => s,
        _ => {
            return Err(format!(
                "tool {} has an input schema that is not an object and was dropped",
                gostd::quote(&name)
            ));
        }
    };
    let input_schema = RawValue::from_string(schema.to_owned()).map_err(|e| e.to_string())?;
    Ok(Tool {
        name,
        title: entry.title.unwrap_or_default(),
        description: entry.description.unwrap_or_default(),
        input_schema: input_schema.into(),
    })
}
