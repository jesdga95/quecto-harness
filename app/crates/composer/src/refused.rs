//! A refused message goes back where it was written: into the field if that is
//! still empty, else ahead of what was typed since, else into its draft.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, Window};
use state::Reply;
use state::quote::Quote;

use crate::{Composer, Draft};

/// The session a first message makes, once the composer has seen it.
type Made = Rc<RefCell<Option<String>>>;

pub(crate) struct First {
    /// The empty screen's draft key.
    key: String,
    /// The sessions there were when it was sent, none of which it can make.
    known: HashSet<String>,
    made: Made,
}

/// A message taken out of the composer, and where it came from.
pub(crate) struct Taken {
    key: String,
    made: Option<Made>,
    pub(crate) message: Draft,
}

/// The refused message's text ahead of the newer one.
fn ahead(refused: String, newer: &str) -> String {
    if newer.trim().is_empty() {
        refused
    } else if refused.is_empty() {
        newer.to_owned()
    } else {
        format!("{refused}\n\n{newer}")
    }
}

impl Composer {
    /// What is about to be sent. The files leave the composer here.
    pub(crate) fn taken(&mut self, quotes: Vec<Quote>, cx: &mut Context<Self>) -> Taken {
        let key = self.shown.draft_key();
        let made = self.shown.session.is_empty().then(|| {
            if let Some(first) = self.first.as_ref().filter(|f| f.key == key) {
                return first.made.clone();
            }
            let app = self.store.app.read(cx);
            let known = app
                .sessions
                .values()
                .flatten()
                .map(|s| s.id.clone())
                .collect();
            let made = Made::default();
            self.first = Some(First {
                key: key.clone(),
                known,
                made: made.clone(),
            });
            made
        });
        let message = Draft {
            text: self.text(cx).to_string(),
            files: std::mem::take(&mut self.files),
            quotes,
        };
        Taken { key, made, message }
    }

    /// Whether the session now on screen is the one a first message made.
    pub(crate) fn born(&mut self) -> bool {
        let id = &self.shown.session;
        let Some(first) = self.first.take_if(|f| !f.known.contains(id)) else {
            self.first = None;
            return false;
        };
        *first.made.borrow_mut() = Some(id.clone());
        true
    }

    pub(crate) fn give_back_if_refused(
        &mut self,
        taken: Taken,
        reply: Reply<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = self.home.clone();
        cx.spawn_in(window, async move |_, cx| {
            let answer = reply.await;
            let composer = home.borrow().clone();
            let back = composer.update_in(cx, |this, window, cx| {
                let ours =
                    |f: &mut First| taken.made.as_ref().is_some_and(|m| Rc::ptr_eq(m, &f.made));
                this.first.take_if(ours);
                if matches!(answer, Ok(Err(_))) {
                    this.give_back(taken, window, cx);
                }
            });
            back.ok();
        })
        .detach();
    }

    /// Saves the reworded queued message. The edit can end before the harness
    /// refuses the new wording, which then has nowhere else to stay.
    pub(crate) fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (key, steer) = (self.shown.draft_key(), self.shown.editing.clone());
        let text = self.text(cx).to_string();
        let reply = self.store.save_steer_edit(text.clone(), cx);
        let home = self.home.clone();
        cx.spawn_in(window, async move |_, cx| {
            if !matches!(reply.await, Ok(Err(_))) {
                return;
            }
            let composer = home.borrow().clone();
            let back = composer.update_in(cx, |this, window, cx| {
                if this.shown.editing != steer {
                    let message = Draft {
                        text,
                        ..Draft::default()
                    };
                    let made = None;
                    this.give_back(Taken { key, made, message }, window, cx);
                }
            });
            back.ok();
        })
        .detach();
    }

    fn give_back(&mut self, taken: Taken, window: &mut Window, cx: &mut Context<Self>) {
        let made = taken.made.and_then(|m| m.borrow().clone());
        let key = made.unwrap_or(taken.key);
        let Draft {
            text,
            mut files,
            mut quotes,
        } = taken.message;
        if key != self.shown.draft_key() {
            let draft = self.drafts.entry(key).or_default();
            draft.text = ahead(text, &draft.text);
            files.append(&mut draft.files);
            draft.files = files;
            quotes.append(&mut draft.quotes);
            draft.quotes = quotes;
            return;
        }
        // While a queued message is being reworded the field is taken.
        if self.shown.editing.is_empty() {
            let text = ahead(text, &self.text(cx));
            self.set_text(text, window, cx);
        } else {
            self.held = ahead(text, &self.held);
        }
        // Over the limit if need be, so that nothing is lost.
        files.append(&mut self.files);
        self.files = files;
        self.quote_first(quotes, cx);
        self.recalled = None;
        cx.notify();
    }

    /// Puts quotes ahead of any taken since.
    pub(crate) fn quote_first(&mut self, mut quotes: Vec<Quote>, cx: &mut Context<Self>) {
        if quotes.is_empty() {
            return;
        }
        self.store.quotes.update(cx, |q, cx| {
            quotes.append(&mut q.items);
            q.items = quotes;
            cx.notify();
        });
    }
}
