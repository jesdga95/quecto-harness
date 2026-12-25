//! What a session has read, which a write checks a file against.

use crate::Runner;
use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

/// Each file a session has read or written, as its size and modification time
/// were then. It outlives the runner, which is rebuilt every turn, so a file
/// read in one turn can be edited in the next.
#[derive(Debug, Default)]
pub struct Seen(Mutex<HashMap<String, Stamp>>);

type Stamp = (u64, Option<SystemTime>);

fn stamp(info: &Metadata) -> Stamp {
    (info.len(), info.modified().ok())
}

/// What a session knows of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    Unread,
    Changed,
    Current,
}

impl Seen {
    pub(crate) fn note(&self, path: &str, info: &Metadata) {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.insert(path.to_owned(), stamp(info));
    }

    pub(crate) fn check(&self, path: &str, info: &Metadata) -> Known {
        let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match files.get(path) {
            None => Known::Unread,
            Some(s) if *s == stamp(info) => Known::Current,
            Some(_) => Known::Changed,
        }
    }
}

impl Runner {
    pub(crate) fn note_seen(&self, path: &str, info: &Metadata) {
        if let Some(seen) = &self.seen {
            seen.note(path, info);
        }
    }

    /// Records a file after the tools changed it. A file that cannot be read
    /// back stays as it was recorded, which the next check reports.
    pub(crate) fn note_file(&self, path: &str) {
        if let Ok(info) = fs::metadata(path) {
            self.note_seen(path, &info);
        }
    }

    /// Refuses to change a file the session has not read, or one that changed
    /// since, so a stale read cannot overwrite someone else's work.
    pub(crate) fn check_seen(&self, arg: &str, path: &str, info: &Metadata) -> Result<(), String> {
        let Some(seen) = &self.seen else {
            return Ok(());
        };
        match seen.check(path, info) {
            Known::Unread => Err(format!(
                "{arg} has not been read in this session: read it first, then retry"
            )),
            Known::Changed => Err(format!(
                "{arg} changed since it was last read: read it again, then retry"
            )),
            Known::Current => Ok(()),
        }
    }
}
