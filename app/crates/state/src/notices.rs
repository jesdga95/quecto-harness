//! Toasts, the one confirm dialog, and passages quoted for the next message.

use crate::quote::Quote;
use futures::channel::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Error,
    Warn,
    Connection,
    Info,
    Ok,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
    pub sticky: bool,
}

pub const TOAST_MS: u64 = 6000;

#[derive(Default)]
pub struct Toasts {
    pub items: Vec<Toast>,
    next: u64,
}

impl Toasts {
    /// The new toast's id, or None when the same one is already up.
    pub fn push(&mut self, text: &str, kind: ToastKind, sticky: bool) -> Option<u64> {
        let text = text.trim().to_owned();
        if self.items.iter().any(|t| t.text == text && t.kind == kind) {
            return None;
        }
        self.next += 1;
        self.items.push(Toast {
            id: self.next,
            kind,
            text,
            sticky,
        });
        Some(self.next)
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|t| t.id != id);
    }

    pub fn dismiss_connection(&mut self) {
        self.items.retain(|t| t.kind != ToastKind::Connection);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ConfirmRequest {
    pub title: String,
    pub body: String,
    pub confirm_label: String,
    pub destructive: bool,
    /// A second way to go ahead.
    pub alternate_label: Option<String>,
}

/// How far full auto reaches when it is turned on in the configuration.
pub const FULL_AUTO_EVERYWHERE: &str =
    "It stays on for every project and every session until you turn it off.";

/// What every picker of full auto asks first. `scope` says how far it reaches.
pub fn full_auto_question(scope: &str) -> ConfirmRequest {
    ConfirmRequest {
        title: "Turn on full auto?".into(),
        body: format!(
            "Every tool call runs with nothing asked and nothing checked: the allowlist stops \
             applying, and the model can run any shell command as you, anywhere on this machine, \
             including ones that delete files or reach the network. {scope}"
        ),
        confirm_label: "Turn on full auto".into(),
        destructive: true,
        alternate_label: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    Confirm,
    Alternate,
    Cancel,
}

#[derive(Default)]
pub struct Confirm {
    pub current: Option<ConfirmRequest>,
    reply: Option<oneshot::Sender<Answered>>,
}

impl Confirm {
    /// A second question replaces the first, which is answered cancel.
    pub fn ask(&mut self, request: ConfirmRequest) -> oneshot::Receiver<Answered> {
        self.answer(Answered::Cancel);
        let (tx, rx) = oneshot::channel();
        self.current = Some(request);
        self.reply = Some(tx);
        rx
    }

    pub fn answer(&mut self, choice: Answered) {
        self.current = None;
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(choice);
        }
    }
}

#[derive(Default)]
pub struct Quotes {
    pub items: Vec<Quote>,
    /// Counts additions, so the composer can take the caret on each.
    pub added: u64,
}

impl Quotes {
    pub fn add(&mut self, text: &str, note: &str) {
        let text = text.trim();
        if !text.is_empty() {
            self.items.push(Quote {
                text: text.to_owned(),
                note: note.trim().to_owned(),
            });
            self.added += 1;
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
    }

    pub fn take(&mut self) -> Vec<Quote> {
        std::mem::take(&mut self.items)
    }
}
