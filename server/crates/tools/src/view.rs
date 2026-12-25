//! A project's files as the app is shown them. Nothing outside the root is
//! read.

use crate::bytes::{into_text, looks_binary};
use crate::find::{SKIP_DIRS, SNIFF};
use crate::walk::{Entry, Step, entries, walk};
use crate::{Runner, sniff};
use config::Config;
use protocol::{DirEntry, FileKind};
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read};
use std::ops::ControlFlow;

/// Why a path is not shown. The ones that name a path carry it relative to the
/// root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewError {
    Outside,
    Missing(String),
    /// A folder where a file was asked for.
    Folder(String),
    NotFolder(String),
    Other(String),
}

/// One file. Only text carries its content; an image is fetched again by the
/// caller as bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub abs: String,
    pub path: String,
    pub kind: FileKind,
    pub mime: &'static str,
    pub bytes: u64,
    pub content: String,
}

/// Resolves a path under the root, with what is there.
fn open(root: &str, p: &str, what: &str) -> Result<(String, String, Metadata), ViewError> {
    // A config with nothing set: only the root is used.
    let r = Runner::new(root, &Config::default()).map_err(ViewError::Other)?;
    let abs = r.resolve_inside(p).map_err(|_| ViewError::Outside)?;
    let rel = r.rel(&abs);
    match fs::metadata(&abs) {
        Ok(info) => Ok((abs, rel, info)),
        Err(e) if e.kind() == ErrorKind::NotFound => Err(ViewError::Missing(rel)),
        Err(_) => Err(unreadable(&rel, what)),
    }
}

fn unreadable(rel: &str, what: &str) -> ViewError {
    ViewError::Other(format!("read {rel}: check the permissions on {what}"))
}

/// Reads a file under the root. Text past the limit is reported as large.
pub fn view_file(root: &str, p: &str, limit: u64) -> Result<View, ViewError> {
    let (abs, path, info) = open(root, p, "the file")?;
    if info.is_dir() {
        return Err(ViewError::Folder(path));
    }
    let mut file = File::open(&abs).map_err(|_| unreadable(&path, "the file"))?;
    let mut data = Vec::new();
    let _ = (&mut file).take(SNIFF as u64).read_to_end(&mut data);
    let mime = sniff::mime(&data);
    let bytes = info.len();
    let kind = if sniff::image_name(mime).is_some() {
        FileKind::Image
    } else if looks_binary(&data) {
        FileKind::Binary
    } else if bytes > limit {
        FileKind::Large
    } else {
        let rest = file.take(limit).read_to_end(&mut data);
        rest.map_err(|e| {
            let e = gostd::op_error("read", &abs, &e);
            ViewError::Other(format!("read {path}: {e}"))
        })?;
        FileKind::Text
    };
    let content = if kind == FileKind::Text {
        into_text(data)
    } else {
        String::new()
    };
    Ok(View {
        abs,
        path,
        kind,
        mime,
        bytes,
        content,
    })
}

/// Lists one folder under the root, folders first and then files, each by name
/// without regard to case. The folder is returned relative to the root, empty
/// for the root itself.
pub fn list_dir(root: &str, p: &str) -> Result<(String, Vec<DirEntry>), ViewError> {
    let p = if p.trim().is_empty() { "." } else { p };
    let (abs, rel, info) = open(root, p, "the folder")?;
    let rel = if rel == "." { String::new() } else { rel };
    if !info.is_dir() {
        return Err(ViewError::NotFolder(rel));
    }
    if fs::read_dir(&abs).is_err() {
        return Err(unreadable(&rel, "the folder"));
    }
    let mut out: Vec<DirEntry> = entries(&abs)
        .into_iter()
        .map(|(name, kind)| {
            let at = gostd::path::join(&[&abs, &name]);
            // A link is listed as what it points to, so a linked folder opens.
            let dir =
                kind.is_dir() || kind.is_symlink() && fs::metadata(&at).is_ok_and(|t| t.is_dir());
            let size = if dir {
                0
            } else {
                fs::symlink_metadata(&at).map_or(0, |i| i.len())
            };
            DirEntry {
                name,
                dir,
                bytes: i64::try_from(size).unwrap_or(i64::MAX),
            }
        })
        .collect();
    out.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase()));
    Ok((rel, out))
}

/// Lists files under the root whose path holds every word of a query, ignoring
/// case. A match in the file name ranks above one in its folders, and a shorter
/// path above a longer one. The walk passes over the folders grep skips.
pub fn find_files(root: &str, query: &str, limit: usize) -> Result<Vec<String>, String> {
    const MOST_SCANNED: usize = 50_000;
    let r = Runner::new(root, &Config::default())?;
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(isize, usize, String)> = Vec::new();
    let mut scanned = 0;
    let _ = walk(&r.root, &mut |Entry { path, name, kind }| {
        if kind.is_dir() {
            let skip = path != r.root && SKIP_DIRS.contains(&name);
            return ControlFlow::Continue(if skip { Step::Skip } else { Step::Into });
        }
        scanned += 1;
        if scanned > MOST_SCANNED {
            return ControlFlow::Break(());
        }
        let rel = r.rel(path);
        let (lower, name) = (rel.to_lowercase(), name.to_lowercase());
        if words.iter().all(|w| lower.contains(w)) {
            let mut rank = words
                .iter()
                .filter(|w| !name.contains(**w))
                .count()
                .cast_signed();
            if words.last().is_some_and(|w| name.starts_with(w)) {
                rank -= 1;
            }
            hits.push((rank, rel.len(), rel));
        }
        ControlFlow::Continue(Step::Into)
    });
    hits.sort_unstable();
    Ok(hits
        .into_iter()
        .take(limit)
        .map(|(_, _, path)| path)
        .collect())
}

/// The absolute path of a file or folder under the root, and the same relative
/// to it, for an action on the path itself rather than its content.
pub fn locate(root: &str, p: &str) -> Result<(String, String), ViewError> {
    open(root, p, "it").map(|(abs, rel, _)| (abs, rel))
}
