//! A folder read top to bottom, each one's entries in the byte order of their
//! names. Links are reported and not followed.

use std::fs::{self, FileType};
use std::ops::ControlFlow;

pub(crate) struct Entry<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub kind: FileType,
}

pub(crate) enum Step {
    Into,
    /// Passes over a folder.
    Skip,
}

/// Visits a path and all below it. An entry that cannot be read is passed over.
/// The visitor's break ends the walk.
pub(crate) fn walk<B>(
    base: &str,
    visit: &mut impl FnMut(Entry) -> ControlFlow<B, Step>,
) -> ControlFlow<B> {
    let Ok(info) = fs::symlink_metadata(base) else {
        return ControlFlow::Continue(());
    };
    step(base, info.file_type(), visit)
}

fn step<B>(
    path: &str,
    kind: FileType,
    visit: &mut impl FnMut(Entry) -> ControlFlow<B, Step>,
) -> ControlFlow<B> {
    let name = gostd::path::base(path);
    if let Step::Skip = visit(Entry { path, name, kind })? {
        return ControlFlow::Continue(());
    }
    if kind.is_dir() {
        for (name, kind) in entries(path) {
            step(&gostd::path::join(&[path, &name]), kind, visit)?;
        }
    }
    ControlFlow::Continue(())
}

/// A folder's entries in the byte order of their names, empty when it cannot be
/// read.
pub(crate) fn entries(dir: &str) -> Vec<(String, FileType)> {
    let read = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut out: Vec<_> = read
        .filter_map(|e| {
            Some((
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().ok()?,
            ))
        })
        .collect();
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    out
}
