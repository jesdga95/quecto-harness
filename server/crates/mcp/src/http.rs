//! A server reached over Streamable HTTP at one address.

use crate::Error;
use crate::jsonrpc::{MAX_FRAME, Message, decode_frames};
use gohttp::{Request, Response};
use mcp_types::HttpSpec;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// A 404 on a request that carried a session id: the server has forgotten the
/// session, and only a new initialize recovers.
pub(crate) const SESSION_EXPIRED: &str = "the server ended the session";

pub(crate) struct Http {
    spec: HttpSpec,
    client: gohttp::Client,
    /// Ends every reply still being read.
    stop: CancellationToken,
    readers: TaskTracker,
    state: Mutex<State>,
}

struct State {
    session: String,
    version: String,
    /// Gone once closed, which ends the channel when the readers have.
    frames: Option<mpsc::Sender<Message>>,
}

/// When a request is given up.
#[derive(Clone)]
pub(crate) struct Until {
    pub cancel: CancellationToken,
    pub deadline: Option<Instant>,
}

impl Until {
    pub fn new(cancel: &CancellationToken, limit: Option<Duration>) -> Until {
        Until {
            cancel: cancel.clone(),
            deadline: limit.map(|d| Instant::now() + d),
        }
    }

    pub fn after(limit: Duration) -> Until {
        Until::new(&CancellationToken::new(), Some(limit))
    }

    pub async fn expired(&self) -> Error {
        let deadline = async {
            match self.deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = self.cancel.cancelled() => Error::canceled(),
            () = deadline => Error::deadline(),
        }
    }
}

pub(crate) fn start(spec: &HttpSpec) -> Result<(Http, mpsc::Receiver<Message>), Error> {
    if spec.url.is_empty() {
        return Err(Error::other("no address is set"));
    }
    if !spec.url.starts_with("http://") && !spec.url.starts_with("https://") {
        return Err(Error::other(format!(
            "{} is not an http or https address",
            spec.url
        )));
    }
    let (frames, received) = mpsc::channel(64);
    let server = Http {
        spec: spec.clone(),
        client: gohttp::Client::default(),
        stop: CancellationToken::new(),
        readers: TaskTracker::new(),
        state: Mutex::new(State {
            session: String::new(),
            version: String::new(),
            frames: Some(frames),
        }),
    };
    Ok((server, received))
}

impl Http {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the negotiated version, which every later request names.
    pub fn set_version(&self, version: &str) {
        version.clone_into(&mut self.state().version);
    }

    pub fn error(&self) -> Option<Error> {
        self.state().frames.is_none().then(|| Error::closed(""))
    }

    fn request(&self, mut req: Request, session: &str, version: &str) -> Request {
        for (name, value) in &self.spec.headers {
            req = req.header(name, value);
        }
        if !session.is_empty() {
            req = req.header("mcp-session-id", session);
        }
        if !version.is_empty() {
            req = req.header("mcp-protocol-version", version);
        }
        req
    }

    /// Posts one frame. The reply is read on its own task, until the caller's
    /// limit ends it or the transport closes.
    pub async fn send(&self, until: &Until, frame: Vec<u8>) -> Result<(), Error> {
        let (session, version, frames) = {
            let state = self.state();
            let Some(frames) = state.frames.clone() else {
                return Err(Error::closed(""));
            };
            (state.session.clone(), state.version.clone(), frames)
        };
        let req = self
            .request(Request::post(&self.spec.url, frame), &session, &version)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        let cancel = self.stop.child_token();
        let reach = |e: gohttp::Error| Error::other(format!("reach {}: {e}", self.spec.url));
        let mut resp = tokio::select! {
            resp = self.client.send(&cancel, &req) => resp.map_err(reach)?,
            e = until.expired() => {
                return Err(e.within(&format!("reach {}", self.spec.url)));
            }
        };
        let sid = resp.header("mcp-session-id");
        if !sid.is_empty() {
            let mut state = self.state();
            if state.session.is_empty() {
                state.session = sid;
            }
        }
        if !resp.ok() {
            return Err(tokio::select! {
                e = refusal(&cancel, &mut resp, !session.is_empty()) => e,
                e = until.expired() => e,
            });
        }
        if resp.status == 202 || resp.status == 204 {
            let drain = resp.body.read(&cancel, 4096);
            let _ = tokio::time::timeout(Duration::from_secs(1), drain).await;
            return Ok(());
        }
        let stream = media_type(&resp.header("content-type")) == "text/event-stream";
        let until = until.clone();
        self.readers.spawn(async move {
            let read = async {
                if stream {
                    read_events(&cancel, resp, &frames).await;
                    return;
                }
                let (raw, stopped) = resp.body.read(&cancel, MAX_FRAME + 1).await;
                if stopped.is_none() && raw.len() <= MAX_FRAME {
                    for m in decode_frames(&raw) {
                        let _ = frames.send(m).await;
                    }
                }
            };
            tokio::select! {
                () = read => {}
                () = cancel.cancelled() => {}
                _ = until.expired() => {}
            }
        });
        Ok(())
    }

    /// Ends the session on the server, as a courtesy that may fail, and stops
    /// every reply still being read.
    pub async fn close(&self) {
        let (session, version) = {
            let mut state = self.state();
            if state.frames.take().is_none() {
                return;
            }
            (state.session.clone(), state.version.clone())
        };
        if !session.is_empty() {
            let req = self.request(Request::delete(&self.spec.url), &session, &version);
            let cancel = CancellationToken::new();
            let sent = self.client.send(&cancel, &req);
            let _ = tokio::time::timeout(Duration::from_secs(2), sent).await;
        }
        self.stop.cancel();
        self.readers.close();
        self.readers.wait().await;
    }
}

/// Turns a refused request into an error the reader can act on.
async fn refusal(cancel: &CancellationToken, resp: &mut Response, had_session: bool) -> Error {
    let code = resp.status;
    if code == 404 && had_session {
        return Error::other(SESSION_EXPIRED);
    }
    if code == 401 || code == 403 {
        return Error::other(format!(
            "the server refused the request (HTTP {code}): check the headers that carry the credential"
        ));
    }
    let (body, _) = resp.body.read(cancel, 512).await;
    let said = gostd::lossy(&body);
    match gostd::trim(&said) {
        "" => Error::other(format!("the server answered HTTP {code}")),
        said => Error::other(format!("the server answered HTTP {code}: {said}")),
    }
}

fn media_type(header: &str) -> String {
    header
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// The events of a stream, as far as they have arrived.
#[derive(Default)]
pub(crate) struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
    event: Vec<u8>,
    has: bool,
}

impl Events {
    /// Takes more of the stream and collects the data of each finished message
    /// event. False when an event is past the frame limit.
    pub fn take(&mut self, mut chunk: &[u8], out: &mut Vec<Vec<u8>>) -> bool {
        while let Some(at) = chunk.iter().position(|b| *b == b'\n') {
            self.line.extend_from_slice(&chunk[..at]);
            chunk = &chunk[at + 1..];
            if !self.line_ended(out) {
                return false;
            }
        }
        self.line.extend_from_slice(chunk);
        self.line.len() < MAX_FRAME
    }

    /// Dispatches what an unterminated stream left.
    pub fn end(&mut self, out: &mut Vec<Vec<u8>>) {
        if !self.line.is_empty() && !self.line_ended(out) {
            return;
        }
        self.dispatch(out);
    }

    fn line_ended(&mut self, out: &mut Vec<Vec<u8>>) -> bool {
        let mut line = std::mem::take(&mut self.line);
        if line.len() >= MAX_FRAME {
            return false;
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() {
            self.dispatch(out);
            return true;
        }
        let colon = line.iter().position(|b| *b == b':').unwrap_or(line.len());
        let (field, value) = line.split_at(colon);
        let value = value.strip_prefix(b":").unwrap_or(value);
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match field {
            b"data" => {
                if self.has {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
                self.has = true;
            }
            b"event" => self.event = value.to_vec(),
            _ => {}
        }
        self.data.len() <= MAX_FRAME
    }

    fn dispatch(&mut self, out: &mut Vec<Vec<u8>>) {
        let data = std::mem::take(&mut self.data);
        if self.has && (self.event.is_empty() || self.event == b"message") {
            out.push(data);
        }
        self.event.clear();
        self.has = false;
    }
}

async fn read_events(cancel: &CancellationToken, mut resp: Response, to: &mpsc::Sender<Message>) {
    let mut events = Events::default();
    let mut ready = Vec::new();
    loop {
        let more = match resp.body.chunk(cancel).await {
            Ok(Some(chunk)) => events.take(&chunk, &mut ready),
            _ => {
                events.end(&mut ready);
                false
            }
        };
        for data in ready.drain(..) {
            for m in decode_frames(&data) {
                let _ = to.send(m).await;
            }
        }
        if !more {
            return;
        }
    }
}
