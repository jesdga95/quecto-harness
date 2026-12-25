//! The two event streams, with resume by sequence number, resync and reconnect.
//! Each is pulled: the consumer awaits `next` on whatever executor it has.

use crate::map::{self, OpenCalls};
use crate::model::{SessionFeed, TurnStatus};
use crate::transport::{ConnEvent, Connection};
use crate::{Client, HarnessEvent};
use futures::StreamExt;
use futures::future::BoxFuture;
use protocol::{Event, FeedChange, FeedStates, Frame, TurnState};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

/// The wait before a stream that ended is opened again.
pub const RECONNECT: Duration = Duration::from_secs(3);

pub struct SessionStream {
    client: Client,
    session: String,
    conn: Option<Connection>,
    calls: OpenCalls,
    failures: u32,
    pending: VecDeque<HarnessEvent>,
    rebuild: bool,
    delay: Option<BoxFuture<'static, ()>>,
    done: bool,
}

impl SessionStream {
    pub(crate) fn new(client: Client, session: String) -> Self {
        let calls = client.recall().replies.remove(&session).unwrap_or_default();
        let mut stream = SessionStream {
            client,
            session,
            conn: None,
            calls,
            failures: 0,
            pending: VecDeque::new(),
            rebuild: false,
            delay: None,
            done: false,
        };
        stream.open();
        stream
    }

    fn open(&mut self) {
        let from = self
            .client
            .recall()
            .seqs
            .get(&self.session)
            .copied()
            .unwrap_or(0);
        let session: String = self
            .session
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        self.conn = Some(
            self.client
                .transport
                .connect(format!("/api/events?session={session}&from={from}")),
        );
    }

    /// The next event, waiting for one. None once the stream is over for good.
    pub async fn next(&mut self) -> Option<HarnessEvent> {
        loop {
            if let Some(event) = self.try_next() {
                return Some(event);
            }
            if self.done {
                return None;
            }
            if let Some(delay) = &mut self.delay {
                delay.await;
                self.delay = None;
                continue;
            }
            if self.rebuild {
                self.rebuild().await;
                continue;
            }
            match &mut self.conn {
                None => self.open(),
                Some(conn) => {
                    let got = conn.events.next().await.unwrap_or(ConnEvent::Closed(None));
                    self.take(got);
                }
            }
        }
    }

    /// An event that has already arrived, so a consumer can apply a burst at once.
    pub fn try_next(&mut self) -> Option<HarnessEvent> {
        while self.pending.is_empty() && !self.done && !self.rebuild && self.delay.is_none() {
            let Some(conn) = &mut self.conn else { break };
            let Ok(got) = conn.events.try_recv() else {
                break;
            };
            self.take(got);
        }
        if self.pending.is_empty() {
            self.pending.extend(map::flush(&mut self.calls));
        }
        self.pending.pop_front()
    }

    fn lost(&mut self, message: Option<String>) {
        self.pending.push_back(HarnessEvent::Connection {
            connected: false,
            message,
        });
    }

    fn take(&mut self, got: ConnEvent) {
        match got {
            ConnEvent::Open => {
                self.failures = 0;
                self.pending.push_back(HarnessEvent::Connection {
                    connected: true,
                    message: None,
                });
            }
            ConnEvent::Message { name, data } => {
                if !name.is_empty() && !Event::NAMES.contains(&name.as_str()) {
                    return;
                }
                let Some(frame) = Frame::parse(&data) else {
                    return;
                };
                if let Some(seq) = frame.seq {
                    self.client.recall().seqs.insert(self.session.clone(), seq);
                }
                if frame.event == Event::Resync {
                    // The transcript is about to be read whole, which covers
                    // whatever is still waiting.
                    self.pending.clear();
                    self.calls.clear();
                    self.conn = None;
                    self.rebuild = true;
                    return;
                }
                let seq = frame.seq.unwrap_or(0);
                // Arguments go out before whatever followed them.
                if !matches!(frame.event, Event::ToolCall(_)) {
                    self.pending.extend(map::flush(&mut self.calls));
                }
                self.pending
                    .extend(map::fold(seq, frame.event, &mut self.calls));
            }
            ConnEvent::Closed(Some(401)) => {
                self.conn = None;
                self.done = true;
                self.lost(Some("Not authorized: run quecto-harness open".into()));
            }
            ConnEvent::Closed(_) => {
                self.conn = None;
                self.failures += 1;
                // One ending on its own says nothing: deleting a session does it.
                if self.failures > 1 {
                    self.lost(None);
                }
                self.delay = Some(self.client.transport.sleep(RECONNECT));
            }
        }
    }

    async fn rebuild(&mut self) {
        match self.client.get_session(&self.session).await {
            Ok(transcript) => {
                self.calls = self
                    .client
                    .recall()
                    .replies
                    .remove(&self.session)
                    .unwrap_or_default();
                self.rebuild = false;
                self.pending.push_back(HarnessEvent::Resync {
                    transcript: Box::new(transcript),
                });
            }
            Err(err) => {
                self.lost(Some(err.message));
                if matches!(err.status, 401 | 404) {
                    self.done = true;
                } else {
                    self.delay = Some(self.client.transport.sleep(RECONNECT));
                }
            }
        }
    }
}

/// A list of those doing something when whole, otherwise one session that changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Feed {
    pub sessions: BTreeMap<String, SessionFeed>,
    pub whole: bool,
}

pub struct FeedStream {
    client: Client,
    conn: Option<Connection>,
    delay: Option<BoxFuture<'static, ()>>,
    done: bool,
}

fn status(state: &TurnState) -> TurnStatus {
    map::status(state)
}

fn read(name: &str, data: &str) -> Option<Feed> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    match name {
        "states" => {
            let wire: FeedStates = serde_json::from_value(value).ok()?;
            let mut sessions: BTreeMap<String, SessionFeed> = BTreeMap::new();
            for (id, state) in wire.states {
                sessions.entry(id).or_default().state = Some(status(&state));
            }
            for (id, running) in wire.running {
                sessions.entry(id).or_default().running = Some(running);
            }
            Some(Feed {
                sessions,
                whole: true,
            })
        }
        "state" => {
            let wire: FeedChange = serde_json::from_value(value).ok()?;
            if wire.session.is_empty() {
                return None;
            }
            let item = SessionFeed {
                state: wire.state.as_ref().map(status),
                running: wire.running,
            };
            Some(Feed {
                sessions: BTreeMap::from([(wire.session, item)]),
                whole: false,
            })
        }
        _ => None,
    }
}

impl FeedStream {
    pub(crate) fn new(client: Client) -> Self {
        let conn = Some(client.transport.connect("/api/events/sessions".into()));
        FeedStream {
            client,
            conn,
            delay: None,
            done: false,
        }
    }

    pub async fn next(&mut self) -> Option<Feed> {
        loop {
            if self.done {
                return None;
            }
            if let Some(delay) = &mut self.delay {
                delay.await;
                self.delay = None;
            }
            match &mut self.conn {
                None => {
                    self.conn = Some(self.client.transport.connect("/api/events/sessions".into()))
                }
                Some(conn) => match conn.events.next().await.unwrap_or(ConnEvent::Closed(None)) {
                    ConnEvent::Open => {}
                    ConnEvent::Message { name, data } => {
                        if let Some(feed) = read(&name, &data) {
                            return Some(feed);
                        }
                    }
                    ConnEvent::Closed(status) => {
                        self.conn = None;
                        self.done = status == Some(401);
                        self.delay = Some(self.client.transport.sleep(RECONNECT));
                    }
                },
            }
        }
    }
}
