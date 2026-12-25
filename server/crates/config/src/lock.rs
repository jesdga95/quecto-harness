//! One process at a time on a state directory, held by flock(2) so that it
//! excludes any other program that locks the same file the same way.

use crate::{Error, fail};
use gostd::{fs::op_error, path};
use std::fs::OpenOptions;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const SESSIONS_LOCK: &str = ".sessions.lock";

/// A held lock. Dropping it lets go.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] std::fs::File);

/// Claims the state directory for the life of the server.
pub fn lock_state(home: &str) -> Result<Lock, Error> {
    lock(home, "lock")
}

/// Claims a sessions directory, which separate state homes may share.
pub fn lock_sessions(dir: &str) -> Result<Lock, Error> {
    lock(dir, SESSIONS_LOCK)
}

fn lock(dir: &str, name: &str) -> Result<Lock, Error> {
    let path = path::join(&[dir, name]);
    let opened = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path);
    let file = match opened {
        Ok(file) => file,
        Err(e) => {
            let e = op_error("open", &path, &e);
            return fail(format!("Open {path}: check the permissions on {dir}: {e}"));
        }
    };
    // SAFETY: the descriptor is open for as long as the file is.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Lock(file));
    }
    let e = io::Error::last_os_error();
    if e.kind() != io::ErrorKind::WouldBlock {
        return fail(format!("Lock {path}: {}", gostd::errno(&e)));
    }
    if name == SESSIONS_LOCK {
        return fail(format!(
            "Another quecto-harness is using the sessions directory {dir}: stop it or choose a separate sessions directory"
        ));
    }
    fail(format!(
        "Another quecto-harness is already running on the state in {dir}: stop it first, or pass --home to use another state directory"
    ))
}
