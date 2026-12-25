//! write: a file replaced whole.

use crate::args::decode;
use crate::bytes::{looks_binary, lossy};
use crate::find::SNIFF;
use crate::{Outcome, Runner};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;

args! {
    pub struct WriteFileArgs("tools.WriteFileArgs") {
        pub path: String => "path",
        pub content: String => "content",
    }
}

/// The largest file read before a write to count the lines it changes. Past it
/// the write still happens, with no counts.
pub(crate) const SNAPSHOT_LIMIT: u64 = 2 << 20;

/// A file as it stood before a write.
pub(crate) enum Snapshot {
    /// Not there, or not readable.
    New,
    Text(Vec<u8>),
    Binary,
    Large,
}

impl Runner {
    /// The result is a summary and not the content, so that the session file
    /// does not carry it twice.
    pub fn write_file(&self, raw: &str) -> Result<Outcome, String> {
        let WriteFileArgs { path: arg, content } = decode("write", raw)?;
        if arg.is_empty() {
            return Err("write needs a path".to_owned());
        }
        let path = self.resolve(&arg)?;
        let (mut verb, mut mode) = ("wrote", 0o644);
        if let Ok(info) = fs::metadata(&path) {
            if info.is_dir() {
                return Err(format!("{arg} is a directory"));
            }
            self.check_seen(&arg, &path, &info)?;
            (verb, mode) = ("replaced", info.permissions().mode() & 0o777);
        }
        let before = snapshot(&path);
        fs::create_dir_all(gostd::path::dir(&path)).map_err(|_| {
            format!("create the folder for {arg}: check the permissions on the project")
        })?;
        config::write_atomic_no_sync(&path, content.as_bytes(), mode)
            .map_err(|e| format!("write {arg}: {e}"))?;
        self.note_file(&path);

        Ok(Outcome {
            output: format!(
                "{verb} {} ({} bytes, {} lines)",
                self.rel(&path),
                content.len(),
                count_lines(content.as_bytes())
            ),
            bytes: content.len(),
            meta: line_counts(&before, content.as_bytes()),
            ..Outcome::default()
        })
    }
}

/// How many lines text spans. A last newline ends a line rather than starting
/// another.
pub(crate) fn count_lines(s: &[u8]) -> usize {
    let ends = memchr::memchr_iter(b'\n', s).count();
    ends + usize::from(!s.is_empty() && !s.ends_with(b"\n"))
}

/// How many lines a write added and removed. A file that was binary or too
/// large before has nothing to count against.
pub(crate) fn line_counts(before: &Snapshot, after: &[u8]) -> Option<BTreeMap<String, Value>> {
    let old = match before {
        Snapshot::New => String::new(),
        Snapshot::Text(old) => lossy(old),
        Snapshot::Binary | Snapshot::Large => return None,
    };
    let d = diff::compute(&old, &lossy(after), 1);
    let entry = |name: &str, n: usize| (name.to_owned(), Value::from(n));
    Some([entry("added", d.added), entry("removed", d.removed)].into())
}

pub(crate) fn snapshot(path: &str) -> Snapshot {
    match fs::metadata(path) {
        Ok(info) if info.len() > SNAPSHOT_LIMIT => return Snapshot::Large,
        Ok(_) => {}
        Err(_) => return Snapshot::New,
    }
    match fs::read(path) {
        Ok(data) if looks_binary(&data[..data.len().min(SNIFF)]) => Snapshot::Binary,
        Ok(data) => Snapshot::Text(data),
        Err(_) => Snapshot::New,
    }
}
