//! Which paths the tools reach. A path argument is resolved through its links,
//! and none may lead into the harness's state folder, which is compared by
//! what it is on the disk rather than by its spelling.

use crate::Runner;
use gostd::path::{self, clean, eval_symlinks, is_abs, join};
use std::fs;
use std::io::ErrorKind;

impl Runner {
    /// A tool path argument as an absolute path, relative ones taken from the
    /// root. A path outside the root resolves; whether it may be used is the
    /// permission policy's call.
    pub(crate) fn resolve(&self, arg: &str) -> Result<String, String> {
        if arg.trim().is_empty() {
            return Err("path is empty".to_owned());
        }
        if arg.contains('\0') {
            return Err("path contains a null byte".to_owned());
        }
        let (prefix, tail) = split_existing(&self.absolute(arg));
        let real = match eval_symlinks(&prefix) {
            Ok(real) => real,
            Err(e) if e.kind() == ErrorKind::NotFound => prefix,
            Err(e) => return Err(format!("resolve {arg}: {}", gostd::errno(&e))),
        };
        let resolved = join(&[&real, &tail]);
        if self.is_hidden(&resolved) {
            return Err(format!(
                "path is in the harness state folder, which no tool reaches: {arg}"
            ));
        }
        Ok(resolved)
    }

    /// `resolve` for what only the project may be read through, such as the
    /// file panel.
    pub(crate) fn resolve_inside(&self, arg: &str) -> Result<String, String> {
        let abs = self.resolve(arg)?;
        if within(&self.root, &abs) {
            Ok(abs)
        } else {
            Err(format!("path is outside the project: {arg}"))
        }
    }

    /// Whether a tool path argument lands outside the project, which the permission
    /// policy asks before a call runs. The saved output and state folders, which
    /// `resolve` answers for itself, are not outside. An empty path is the project.
    pub fn outside(&self, arg: &str) -> bool {
        if arg.trim().is_empty() || arg.contains('\0') {
            return false;
        }
        let real = real_path(&self.absolute(arg));
        !within(&self.root, &real) && !self.is_spill(&real) && !self.is_hidden(&real)
    }

    /// `resolve` for the tools that only read, which also reach the folder
    /// cut-off output is saved to, by the absolute path a result named.
    pub(crate) fn resolve_read(&self, arg: &str) -> Result<String, String> {
        if is_abs(arg) && !arg.contains('\0') {
            let real = real_path(&clean(arg));
            if self.is_spill(&real) {
                return Ok(real);
            }
        }
        self.resolve(arg)
    }

    fn absolute(&self, arg: &str) -> String {
        if is_abs(arg) {
            clean(arg)
        } else {
            join(&[&self.root, arg])
        }
    }

    pub(crate) fn is_spill(&self, abs: &str) -> bool {
        !self.spill.is_empty() && within(&self.spill, abs)
    }

    fn is_hidden(&self, abs: &str) -> bool {
        !self.hidden.is_empty() && path::inside(abs, &self.hidden)
    }

    /// The path as the model asked for it, relative to the project root. A
    /// path outside the project stays absolute.
    pub(crate) fn rel(&self, abs: &str) -> String {
        if abs == self.root {
            return ".".to_owned();
        }
        if !within(&self.root, abs) {
            return abs.to_owned();
        }
        let below = abs.strip_prefix(self.root.as_str()).unwrap_or(abs);
        below.trim_start_matches('/').to_owned()
    }
}

/// Follows the links in the part of a path that exists.
pub(crate) fn real_path(p: &str) -> String {
    let (prefix, tail) = split_existing(p);
    match eval_symlinks(&prefix) {
        Ok(real) => join(&[&real, &tail]),
        Err(_) => p.to_owned(),
    }
}

/// Whether a path is a folder or lies under it, by spelling. Both are clean
/// and absolute.
pub(crate) fn within(base: &str, p: &str) -> bool {
    p.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || base.ends_with('/'))
}

/// Walks up until a component exists, so a write target under a folder that is
/// not there yet still has its parent's links followed.
fn split_existing(p: &str) -> (String, String) {
    let mut prefix = p.to_owned();
    let mut tail = String::new();
    loop {
        let parent = path::dir(&prefix);
        if parent == prefix || fs::symlink_metadata(&prefix).is_ok() {
            return (prefix, tail);
        }
        tail = join(&[path::base(&prefix), &tail]);
        prefix = parent;
    }
}
