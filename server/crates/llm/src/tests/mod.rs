//! What each protocol sends and reads, against a scripted server on this
//! machine. The files in testdata hold what the Go code sent and returned.

mod anthropic;
mod basalt;
mod basalt_captured;
mod chat;
mod golden;
mod responses;
mod sampling;
mod stream;

use crate::*;
use gohttp::testing::{Reply as Answer, Server};
use serde_json::Value;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

pub fn never() -> CancellationToken {
    CancellationToken::new()
}

pub fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}

/// A capture of a real server's reply.
pub fn fixture(name: &str) -> Vec<u8> {
    let path = repo("server/crates/llm/testdata/captured").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn json(status: u16, body: impl Into<Vec<u8>>) -> Answer {
    Answer::new(status, body).header("Content-Type", "application/json")
}

pub fn event_stream(raw: impl Into<Vec<u8>>) -> Answer {
    Answer::new(200, raw).header("Content-Type", "text/event-stream")
}

pub fn client(server: &Server, protocol: &str) -> Client {
    Client::new(&server.url, "", protocol)
}

pub fn ask(text: &str) -> ChatRequest {
    ChatRequest {
        model: "m".to_owned(),
        messages: vec![Message::new("user", text)],
        max_tokens: 10,
        ..ChatRequest::default()
    }
}

/// One turn, with every event it reported.
pub async fn chat(c: &Client, req: &ChatRequest) -> (Reply, Vec<Event>, Result<(), Error>) {
    let mut events = Vec::new();
    let (reply, end) = c
        .chat(&never(), req, &mut |e| {
            events.push(e);
            Ok(())
        })
        .await;
    (reply, events, end)
}

pub async fn frames(protocol: &str, sent: &[&str]) -> (Reply, Vec<Event>, Result<(), Error>) {
    let owned: Vec<String> = sent.iter().map(|s| (*s).to_owned()).collect();
    let server = Server::start(move |_| {
        Answer::frames(&owned.iter().map(String::as_str).collect::<Vec<_>>())
    })
    .await;
    chat(&client(&server, protocol), &ask("hi")).await
}

pub fn parsed(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

pub fn raw(text: &str) -> gostd::Raw {
    gostd::from_str(text).unwrap()
}

pub fn read_tool() -> Tool {
    Tool::function("read", "Read a file", raw(r#"{"type":"object"}"#))
}
