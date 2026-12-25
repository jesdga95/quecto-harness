//! Writing sessions. Writes coalesce, and each is a snapshot taken under the
//! lock, so a file never goes back to an older state.

use crate::Engine;
use crate::session::{Inner, Session};
use std::sync::{Arc, MutexGuard, PoisonError};

impl Engine {
    /// Writes the session and returns once the file holds it, flushed to disk.
    pub(crate) fn save(&self, s: &Session) {
        let mut inner = s.lock();
        if inner.gone {
            return;
        }
        inner.dirty = true;
        inner.durable = true;
        if inner.saving {
            drop(idle(s, inner));
        } else {
            inner.saving = true;
            drop(inner);
            self.write_session(s);
        }
    }

    /// Writes the session in the background without a flush, so a turn does
    /// not wait on the disk between steps.
    pub(crate) fn save_soon(&self, s: &Arc<Session>) {
        {
            let mut inner = s.lock();
            if inner.gone {
                return;
            }
            inner.dirty = true;
            if inner.saving {
                return;
            }
            inner.saving = true;
        }
        let (engine, session) = (self.arc(), s.clone());
        self.spawn(move || engine.write_session(&session));
    }

    /// Blocks until no write is under way.
    pub(crate) fn wait_saved(&self, s: &Session) {
        drop(idle(s, s.lock()));
    }

    /// Writes until nothing is left unwritten. The caller has set `saving`.
    fn write_session(&self, s: &Session) {
        let mut inner = s.lock();
        while inner.dirty && !inner.gone {
            let durable = std::mem::take(&mut inner.durable);
            inner.dirty = false;
            let doc = inner.snapshot();
            drop(inner);
            let written = if durable {
                self.store.save(&doc)
            } else {
                self.store.save_no_sync(&doc)
            };
            if let Err(e) = written {
                self.publish_error(&s.id, "save", &e.to_string());
            }
            inner = s.lock();
        }
        inner.saving = false;
        s.idle.notify_all();
    }
}

fn idle<'a>(s: &'a Session, mut inner: MutexGuard<'a, Inner>) -> MutexGuard<'a, Inner> {
    while inner.saving {
        inner = s.idle.wait(inner).unwrap_or_else(PoisonError::into_inner);
    }
    inner
}
