//! The notes in memory.md, one a line, which are sent with every prompt.

use crate::{Error, Store, fail, write_atomic};
use gostd::fs::op_error;
use std::fs::{self, File};
use std::io::{self, Read};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most memory.md may hold.
pub const MAX_MEMORY_BYTES: usize = 4096;

/// Orders every read and write of memory.md.
static MEMORY: Mutex<()> = Mutex::new(());

fn hold() -> MutexGuard<'static, ()> {
    MEMORY.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Store {
    /// The saved notes.
    pub fn memory(&self) -> Result<Vec<String>, Error> {
        let _held = hold();
        self.read_memory()
    }

    /// Appends one note. A note already saved is not repeated.
    pub fn remember(&self, note: &str) -> Result<(), Error> {
        let note = note.trim();
        if note.is_empty() || note.contains(['\r', '\n']) {
            return fail("A note is one line of text");
        }
        let _held = hold();
        let mut notes = self.read_memory()?;
        if notes.iter().any(|n| n == note) {
            return Ok(());
        }
        notes.push(note.to_owned());
        self.write_memory(&notes)
    }

    /// Removes one note, given as it is saved.
    pub fn forget(&self, note: &str) -> Result<(), Error> {
        let _held = hold();
        let mut notes = self.read_memory()?;
        let Some(i) = notes.iter().position(|n| n == note.trim()) else {
            return fail("No saved note reads that: give it exactly as saved");
        };
        notes.remove(i);
        self.write_memory(&notes)
    }

    /// Replaces the notes, provided they still read as `base`.
    pub fn set_memory(&self, base: &[String], notes: &[String]) -> Result<Vec<String>, Error> {
        let _held = hold();
        if self.read_memory()? != note_lines(&base.join("\n")) {
            return Err(Error::MemoryChanged);
        }
        self.write_memory(&note_lines(&notes.join("\n")))?;
        self.read_memory()
    }

    /// Writes notes over a memory.md that cannot be read. One that reads again
    /// by now is not replaced.
    pub fn replace_memory(&self, notes: &[String]) -> Result<Vec<String>, Error> {
        let _held = hold();
        match self.read_memory() {
            Ok(_) => return Err(Error::MemoryChanged),
            Err(e @ Error::MemoryNotFile(_)) => return Err(e),
            Err(_) => {}
        }
        self.write_memory(&note_lines(&notes.join("\n")))?;
        self.read_memory()
    }

    /// Reads no more of memory.md than the limit allows. Anything but a regular
    /// file is refused before it is opened, since opening a pipe waits for a
    /// writer.
    fn read_memory(&self) -> Result<Vec<String>, Error> {
        let path = &self.paths().memory;
        let not_file = || {
            Err(Error::MemoryNotFile(format!(
                "{path} is not a regular file: move it aside, then open Settings again"
            )))
        };
        match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Ok(info) if !info.is_file() => return not_file(),
            _ => {}
        }
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) => return fail(format!("Read {path}: {}", op_error("open", path, &e))),
        };
        if !file.metadata().is_ok_and(|info| info.is_file()) {
            return not_file();
        }
        let mut raw = Vec::new();
        if let Err(e) = file.take(MAX_MEMORY_BYTES as u64 + 1).read_to_end(&mut raw) {
            return fail(format!("Read {path}: {}", op_error("read", path, &e)));
        }
        if raw.len() > MAX_MEMORY_BYTES {
            return fail(format!(
                "{path} is over {MAX_MEMORY_BYTES} bytes: shorten it"
            ));
        }
        match std::str::from_utf8(&raw) {
            Ok(text) => Ok(note_lines(text)),
            Err(_) => fail(format!("{path} is not UTF-8 text")),
        }
    }

    fn write_memory(&self, notes: &[String]) -> Result<(), Error> {
        let data: String = notes.iter().flat_map(|n| [n, "\n"]).collect();
        if data.len() > MAX_MEMORY_BYTES {
            return fail(format!(
                "Memory is full at {MAX_MEMORY_BYTES} bytes: delete a note first"
            ));
        }
        write_atomic(&self.paths().memory, data.as_bytes(), 0o600)
    }
}

fn note_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}
