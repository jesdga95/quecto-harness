//! The two event streams: one session's events, and every session's status.

use crate::App;
use crate::hub::{Frame, Queue};
use crate::reply::{self, Body, Obj, Reply};
use crate::request::Req;
use hyper::StatusCode;
use hyper::body::Bytes;
use hyper::header::{self, HeaderName};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Keeps a stream that is waiting on a slow model from being closed.
const PING: Duration = Duration::from_secs(20);

fn stream(rx: mpsc::Receiver<Bytes>) -> Reply {
    let mut out = reply::empty(StatusCode::OK);
    *out.body_mut() = Body::Stream(rx);
    reply::set(&mut out, header::CONTENT_TYPE, "text/event-stream");
    reply::set(&mut out, header::CACHE_CONTROL, "no-store");
    reply::set(&mut out, header::CONNECTION, "keep-alive");
    reply::set(&mut out, HeaderName::from_static("x-accel-buffering"), "no");
    out
}

fn wire(f: Frame) -> Bytes {
    format!("id: {}\nevent: {}\ndata: {}\n\n", f.seq, f.kind, f.data).into()
}

/// Sends what is queued until the reader goes or the queue closes, with a ping
/// between.
async fn pump<T>(tx: mpsc::Sender<Bytes>, live: Arc<Queue<T>>, wire: fn(T) -> Bytes) {
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    loop {
        let bytes = tokio::select! {
            () = tx.closed() => return,
            item = live.next() => match item {
                Some(item) => wire(item),
                None => return,
            },
            _ = ping.tick() => Bytes::from_static(b":ping\n\n"),
        };
        if tx.send(bytes).await.is_err() {
            return;
        }
    }
}

/// Streams one session's events after the later of `from` and Last-Event-ID,
/// each the number of a frame the reader already has.
pub fn events(app: &Arc<App>, req: &Req) -> Reply {
    let session = req.query("session");
    if session.is_empty() {
        return reply::error(StatusCode::BAD_REQUEST, "No session: pass ?session=<id>");
    }
    let mut from: i64 = req.query("from").parse().unwrap_or(0);
    if let Ok(seen) = req.header(HeaderName::from_static("last-event-id")).parse() {
        from = from.max(seen);
    }
    let mut subscription = app.hub.subscribe(&session, from);
    let (tx, rx) = mpsc::channel(16);
    let replay: Vec<u8> = subscription
        .replay
        .drain(..)
        .map(wire)
        .fold(Vec::new(), |mut out, b| {
            out.extend_from_slice(&b);
            out
        });
    tokio::spawn(async move {
        if !replay.is_empty() && tx.send(replay.into()).await.is_err() {
            return;
        }
        pump(tx, subscription.live.clone(), wire).await;
        drop(subscription);
    });
    stream(rx)
}

/// Streams every session's status and running commands: what is busy first,
/// then each change.
pub async fn sessions(app: &Arc<App>) -> Reply {
    // Watched before the list is read, so a change between is sent again.
    let watch = app.hub.watch();
    let first = app
        .blocking(|app| {
            let states: std::collections::BTreeMap<String, String> = app
                .engine
                .busy()
                .into_iter()
                .map(|(id, state)| (id, state.as_str().to_owned()))
                .collect();
            let list = Obj::new()
                .put("states", &states)
                .put("running", &app.engine.background());
            format!(
                "event: states\ndata: {}\n\n",
                gojson::to_string(&list).unwrap_or_default()
            )
        })
        .await;
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        if tx.send(first.into()).await.is_err() {
            return;
        }
        let wire = |data: String| format!("event: state\ndata: {data}\n\n").into();
        pump(tx, watch.live.clone(), wire).await;
        drop(watch);
    });
    stream(rx)
}
