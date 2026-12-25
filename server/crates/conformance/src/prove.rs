//! Deliberate changes of behaviour that the recordings have to reject. Each
//! stands between the server and the recorder, so no server has to be rebuilt.

use crate::fake::contains;
use crate::record::replace;
use crate::run::Event;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy)]
pub enum Kind {
    /// The first user message of a model request has its keys the other way round.
    ReorderedKey,
    /// The title event never arrives.
    DroppedEvent,
    /// A tool words one error differently.
    ChangedError,
    /// What was saved of the sessions is gone when the server starts again.
    SkippedWrite,
}

#[derive(Clone)]
pub struct Mutation {
    pub name: &'static str,
    /// The scenarios it is judged by.
    pub run: &'static str,
    kind: Kind,
    applied: Arc<AtomicUsize>,
}

pub fn mutations() -> Vec<Mutation> {
    [
        (
            "reordered JSON key in a model request",
            "^(llamacpp|chat)_",
            Kind::ReorderedKey,
        ),
        (
            "dropped event",
            "^(llamacpp_turn$|titles)",
            Kind::DroppedEvent,
        ),
        ("changed error string", "^tool_read", Kind::ChangedError),
        (
            "skipped session write",
            "^(crash|shutdown|restart)_",
            Kind::SkippedWrite,
        ),
    ]
    .into_iter()
    .map(|(name, run, kind)| Mutation {
        name,
        run,
        kind,
        applied: Arc::default(),
    })
    .collect()
}

/// `{"role":"user","content":"..."` with the two keys swapped.
fn swap_role(body: &[u8]) -> Option<Vec<u8>> {
    let head = br#"{"role":"user","content":""#;
    let from = body.windows(head.len()).position(|w| w == head)?;
    let text = from + head.len();
    let mut end = text;
    while *body.get(end)? != b'"' {
        end += 1 + usize::from(body[end] == b'\\');
    }
    Some(
        [
            &body[..from],
            br#"{"content":""#,
            &body[text..end],
            br#"","role":"user""#,
            &body[end + 1..],
        ]
        .concat(),
    )
}

impl Mutation {
    /// How often the change has been made.
    pub fn applied(&self) -> usize {
        self.applied.load(Ordering::Relaxed)
    }

    fn count(&self) {
        self.applied.fetch_add(1, Ordering::Relaxed);
    }

    /// Changes a model request.
    pub fn request(&self, body: &mut Vec<u8>) {
        match self.kind {
            Kind::ReorderedKey => {
                if let Some(swapped) = swap_role(body) {
                    *body = swapped;
                    self.count();
                }
            }
            _ => self.output(body),
        }
    }

    /// Changes anything else the server said.
    pub fn output(&self, text: &mut Vec<u8>) {
        if matches!(self.kind, Kind::ChangedError) && contains(text, b": no such file") {
            *text = replace(text, b": no such file", b": file not found");
            self.count();
        }
    }

    /// Changes an event, or says it is to be dropped.
    pub fn event(&self, event: &mut Event) -> bool {
        if matches!(self.kind, Kind::DroppedEvent) && event.kind == "title" {
            self.count();
            return false;
        }
        let mut data = std::mem::take(&mut event.data).into_bytes();
        self.output(&mut data);
        event.data = String::from_utf8_lossy(&data).into_owned();
        true
    }

    /// Acts on the state folder while the server is stopped.
    pub fn while_down(&self, home: &Path) {
        if !matches!(self.kind, Kind::SkippedWrite) {
            return;
        }
        let sessions = std::fs::read_dir(home.join("sessions"));
        for file in sessions.into_iter().flatten().flatten() {
            if std::fs::remove_file(file.path()).is_ok() {
                self.count();
            }
        }
    }
}
