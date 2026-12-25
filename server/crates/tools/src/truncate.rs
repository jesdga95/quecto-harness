//! Output cut to a size, keeping its head and its tail.

use crate::bytes::{into_text, starts_char};
use std::fs::File;
use std::io::Write;

/// Keeps the head and the tail of text within limit bytes, cutting between
/// lines where one is close. The marker is added on top of the limit, so it
/// cannot itself be cut. Zero is no limit.
pub fn truncate(s: &str, limit: usize) -> (String, bool) {
    let (out, cut) = cut(s.as_bytes(), limit);
    (into_text(out), cut)
}

pub(crate) fn cut(s: &[u8], limit: usize) -> (Vec<u8>, bool) {
    if limit == 0 || s.len() <= limit {
        return (s.to_vec(), false);
    }
    let head = limit * 2 / 3;
    let tail = limit - head;
    let head = head_end(s, head);
    let tail = tail_start(s, s.len() - tail).max(head);
    if tail == head {
        return (s.to_vec(), false);
    }
    (joined(&s[..head], tail - head, &s[tail..]), true)
}

fn joined(head: &[u8], omitted: usize, tail: &[u8]) -> Vec<u8> {
    let marker = format!("\n... {omitted} bytes omitted ...\n");
    [head, marker.as_bytes(), tail].concat()
}

/// Moves a cut forward to the next line break within 512 bytes, and otherwise
/// back to the start of a character.
fn head_end(s: &[u8], mut at: usize) -> usize {
    let end = s.len().min(at + 512);
    if let Some(i) = s[at..end].iter().position(|b| *b == b'\n') {
        return at + i + 1;
    }
    while at > 0 && s.get(at).is_some_and(|b| !starts_char(*b)) {
        at -= 1;
    }
    at
}

/// Moves a cut back to the previous line break within 512 bytes, and otherwise
/// forward to the start of a character.
fn tail_start(s: &[u8], mut at: usize) -> usize {
    let start = at.saturating_sub(512);
    if let Some(i) = s[start..at].iter().rposition(|b| *b == b'\n') {
        return start + i + 1;
    }
    while at < s.len() && !starts_char(s[at]) {
        at += 1;
    }
    at
}

/// The most of one command's output that is saved to its file.
pub(crate) const SPILL_CAP: usize = 16 << 20;

/// A command's output as it arrives. A head and a tail are kept, so a command
/// that floods its pipe cannot exhaust memory.
#[derive(Default)]
pub(crate) struct Collected {
    keep: usize,
    head: Vec<u8>,
    tail: Vec<u8>,
    pub total: usize,
    /// Receives every byte as well, up to the cap, until the output ends. A
    /// failed write drops it.
    pub spill: Option<File>,
    pub spill_failed: bool,
    pub spilled: usize,
}

impl Collected {
    pub fn new(limit: usize, spill: Option<File>) -> Self {
        Collected {
            keep: (limit * 4).max(4096),
            spill,
            ..Collected::default()
        }
    }

    #[cfg(test)]
    pub fn with_room(keep: usize) -> Self {
        Collected {
            keep,
            ..Collected::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len();
        let room = bytes.len().min(self.keep - self.head.len());
        self.head.extend_from_slice(&bytes[..room]);
        self.tail.extend_from_slice(bytes);
        // Trimmed at twice the size, so that short writes do not each move it.
        if self.tail.len() > self.keep * 2 {
            self.tail.drain(..self.tail.len() - self.keep);
        }
        if let Some(file) = &mut self.spill
            && self.spilled < SPILL_CAP
        {
            let chunk = &bytes[..bytes.len().min(SPILL_CAP - self.spilled)];
            if file.write_all(chunk).is_err() {
                self.spill = None;
                self.spill_failed = true;
            }
            self.spilled += chunk.len();
        }
    }

    /// The output cut to limit bytes. The marker counts every byte dropped,
    /// with the ones that were never kept.
    pub fn render(&self, limit: usize) -> (String, bool) {
        let (out, cut) = self.render_bytes(limit);
        (into_text(out), cut)
    }

    fn render_bytes(&self, limit: usize) -> (Vec<u8>, bool) {
        let (head, total) = (&self.head[..], self.total);
        let tail = &self.tail[self.tail.len().saturating_sub(self.keep)..];
        let missing = total - head.len();
        if missing <= tail.len() {
            return cut(&[head, &tail[tail.len() - missing..]].concat(), limit);
        }
        let limit = if limit == 0 {
            head.len() + tail.len()
        } else {
            limit
        };
        let front = limit * 2 / 3;
        let back = (limit - front).min(tail.len());
        let front = head_end(head, front.min(head.len()));
        let back = tail_start(tail, tail.len() - back);
        let omitted = total - front - (tail.len() - back);
        (joined(&head[..front], omitted, &tail[back..]), true)
    }
}
