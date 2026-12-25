//! Fans each session's events out to the pages attached to it, and keeps a
//! short replay so a reconnect does not lose the middle of a turn. A channel's
//! lock is taken before the hub's own, never after.

use engine_api::{Event, Publisher};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;

/// How many frames a session replays.
const RING: usize = 512;
/// How many frames may wait for one reader.
const QUEUE: usize = 256;
/// How long a run of streamed text is held before it goes out as one frame.
const COALESCE: Duration = Duration::from_millis(50);

/// One event as it goes on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub seq: i64,
    pub kind: &'static str,
    pub data: String,
}

struct Waiting<T> {
    items: VecDeque<T>,
    closed: bool,
    /// Fell behind: nothing more is queued.
    muted: bool,
}

/// A reader's queue, which the sending side may empty.
pub struct Queue<T> {
    waiting: Mutex<Waiting<T>>,
    ready: Notify,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T> Queue<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            waiting: Mutex::new(Waiting {
                items: VecDeque::new(),
                closed: false,
                muted: false,
            }),
            ready: Notify::new(),
        })
    }

    /// The next item, or None once the queue is closed and empty.
    pub async fn next(&self) -> Option<T> {
        loop {
            let ready = self.ready.notified();
            {
                let mut w = held(&self.waiting);
                if let Some(item) = w.items.pop_front() {
                    return Some(item);
                }
                if w.closed {
                    return None;
                }
            }
            ready.await;
        }
    }

    /// The next item if one is waiting.
    pub fn try_next(&self) -> Option<T> {
        held(&self.waiting).items.pop_front()
    }

    fn close(&self) {
        held(&self.waiting).closed = true;
        self.ready.notify_one();
    }
}

struct Run {
    id: u64,
    kind: &'static str,
    text: String,
}

#[derive(Default)]
struct Channel {
    dropped: bool,
    seq: i64,
    ring: VecDeque<Frame>,
    subs: HashMap<u64, Arc<Queue<Frame>>>,
    next: u64,
    run: Option<Run>,
}

#[derive(Default)]
struct Maps {
    sessions: HashMap<String, Arc<Mutex<Channel>>>,
    watchers: HashMap<u64, Arc<Queue<String>>>,
    next: u64,
}

struct Inner {
    maps: Mutex<Maps>,
    runtime: tokio::runtime::Handle,
}

/// Clones share the channels.
#[derive(Clone)]
pub struct Hub(Arc<Inner>);

/// A reader attached to one session. Dropping it detaches it.
pub struct Subscription {
    pub replay: Vec<Frame>,
    pub live: Arc<Queue<Frame>>,
    channel: Arc<Mutex<Channel>>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        held(&self.channel).subs.remove(&self.id);
    }
}

/// A reader of every session's status. Dropping it detaches it.
pub struct Watch {
    pub live: Arc<Queue<String>>,
    hub: Hub,
    id: u64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        held(&self.hub.0.maps).watchers.remove(&self.id);
    }
}

/// The payload of a frame: the fields with the type and number, keys sorted.
/// The two are written last, so no field can rewind a reader.
fn encode(kind: &str, seq: i64, fields: &BTreeMap<&'static str, Box<RawValue>>) -> String {
    let mut out: BTreeMap<&str, Box<RawValue>> =
        fields.iter().map(|(k, v)| (*k, v.clone())).collect();
    for (name, value) in [
        ("type", gojson::to_string(kind)),
        ("seq", gojson::to_string(&seq)),
    ] {
        if let Ok(raw) = value.and_then(RawValue::from_string) {
            out.insert(name, raw);
        }
    }
    serde_json::to_string(&out).unwrap_or_else(|_| {
        format!(
            r#"{{"kind":"internal","message":"An event could not be encoded","seq":{seq},"type":"error"}}"#
        )
    })
}

fn resync(seq: i64) -> Frame {
    Frame {
        seq,
        kind: "resync",
        data: encode("resync", seq, &BTreeMap::new()),
    }
}

impl Channel {
    fn emit(&mut self, kind: &'static str, fields: &BTreeMap<&'static str, Box<RawValue>>) {
        self.seq += 1;
        let frame = Frame {
            seq: self.seq,
            kind,
            data: encode(kind, self.seq, fields),
        };
        self.ring.push_back(frame.clone());
        while self.ring.len() > RING {
            self.ring.pop_front();
        }
        for queue in self.subs.values() {
            let mut w = held(&queue.waiting);
            if w.muted {
                continue;
            }
            if w.items.len() < QUEUE {
                w.items.push_back(frame.clone());
            } else {
                // A page that fell behind is told to refetch.
                w.muted = true;
                w.items.clear();
                w.items.push_back(resync(self.seq));
            }
            drop(w);
            queue.ready.notify_one();
        }
    }

    /// Puts the text waiting on the wire.
    fn flush(&mut self) {
        let Some(run) = self.run.take() else { return };
        if !run.text.is_empty() {
            let event = Event::new(run.kind).field("text", &run.text);
            self.emit(event.kind, &event.fields);
        }
    }
}

impl Hub {
    /// Timers run on `runtime`, so events may be published from any thread.
    pub fn new(runtime: tokio::runtime::Handle) -> Hub {
        Hub(Arc::new(Inner {
            maps: Mutex::default(),
            runtime,
        }))
    }

    /// Runs `f` on a session's channel, making one when there is none.
    fn with<R>(&self, session: &str, f: impl FnOnce(&Arc<Mutex<Channel>>, &mut Channel) -> R) -> R {
        loop {
            let channel = held(&self.0.maps)
                .sessions
                .entry(session.to_owned())
                .or_default()
                .clone();
            let mut c = held(&channel);
            // Dropped while this waited: take the one that replaces it.
            if !c.dropped {
                return f(&channel, &mut c);
            }
        }
    }

    fn existing(&self, session: &str) -> Option<Arc<Mutex<Channel>>> {
        held(&self.0.maps).sessions.get(session).cloned()
    }

    /// One session's record, to every watcher. A watcher that cannot keep up
    /// is closed, and the list it reopens with is current.
    fn tell_watchers(&self, session: &str, fields: &BTreeMap<&'static str, Box<RawValue>>) {
        let mut out: BTreeMap<&str, Box<RawValue>> = BTreeMap::new();
        if let Ok(raw) = gojson::to_string(session).and_then(RawValue::from_string) {
            out.insert("session", raw);
        }
        out.extend(fields.iter().map(|(k, v)| (*k, v.clone())));
        let Ok(data) = serde_json::to_string(&out) else {
            return;
        };
        held(&self.0.maps).watchers.retain(|_, queue| {
            let mut w = held(&queue.waiting);
            let room = w.items.len() < QUEUE;
            if room {
                w.items.push_back(data.clone());
            } else {
                w.closed = true;
            }
            drop(w);
            queue.ready.notify_one();
            room
        });
    }

    /// Adds streamed text to the run a session is building. A run holds one
    /// kind, and is timed from its first fragment.
    fn hold(&self, channel: &Arc<Mutex<Channel>>, c: &mut Channel, event: &Event) {
        if c.run.as_ref().is_some_and(|run| run.kind != event.kind) {
            c.flush();
        }
        let text = event.text().unwrap_or_default();
        if let Some(run) = &mut c.run {
            run.text.push_str(&text);
            return;
        }
        c.next += 1;
        let id = c.next;
        c.run = Some(Run {
            id,
            kind: event.kind,
            text,
        });
        let channel = Arc::downgrade(channel);
        self.0.runtime.spawn(async move {
            tokio::time::sleep(COALESCE).await;
            let Some(channel) = channel.upgrade() else {
                return;
            };
            let mut c = held(&channel);
            if !c.dropped && c.run.as_ref().is_some_and(|run| run.id == id) {
                c.flush();
            }
        });
    }

    /// The replay after `from` and the live queue. A number the replay no
    /// longer covers, or one this hub never reached, gets one resync frame.
    pub fn subscribe(&self, session: &str, from: i64) -> Subscription {
        self.with(session, |channel, c| {
            let live = Queue::new();
            c.next += 1;
            let id = c.next;
            c.subs.insert(id, live.clone());
            let from = from.max(0);
            let base = c.ring.front().map_or(1, |f| f.seq);
            let replay = if from == c.seq {
                Vec::new()
            } else if from > c.seq || from < base - 1 {
                vec![resync(c.seq)]
            } else {
                c.ring.iter().filter(|f| f.seq > from).cloned().collect()
            };
            Subscription {
                replay,
                live,
                channel: channel.clone(),
                id,
            }
        })
    }

    /// Every session's status changes.
    pub fn watch(&self) -> Watch {
        let mut maps = held(&self.0.maps);
        maps.next += 1;
        let id = maps.next;
        let live = Queue::new();
        maps.watchers.insert(id, live.clone());
        Watch {
            live,
            hub: self.clone(),
            id,
        }
    }

    /// The last number a session reached.
    pub fn seq(&self, session: &str) -> i64 {
        self.existing(session).map_or(0, |c| held(&c).seq)
    }
}

impl Publisher for Hub {
    fn publish(&self, session: &str, event: Event) {
        // A listed state and a process count change the list, not the turn.
        if matches!(event.kind, "listed" | "procs") {
            return self.tell_watchers(session, &event.fields);
        }
        self.with(session, |channel, c| {
            if matches!(event.kind, "delta" | "reasoning") {
                return self.hold(channel, c, &event);
            }
            c.flush();
            c.emit(event.kind, &event.fields);
            if event.kind == "status" {
                self.tell_watchers(session, &event.fields);
            }
        });
    }

    fn mark(&self, session: &str) -> i64 {
        let Some(channel) = self.existing(session) else {
            return 0;
        };
        let mut c = held(&channel);
        if c.dropped {
            return 0;
        }
        c.flush();
        c.seq
    }

    fn drop_session(&self, session: &str) {
        let Some(channel) = self.existing(session) else {
            return;
        };
        let mut c = held(&channel);
        if c.dropped {
            return;
        }
        c.run = None;
        for queue in c.subs.values() {
            queue.close();
        }
        c.subs.clear();
        c.dropped = true;
        held(&self.0.maps).sessions.remove(session);
    }
}
