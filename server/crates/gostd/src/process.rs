//! What a process inherits from the one that started it, and what its own
//! children are given.

use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::process::Command;
use std::sync::OnceLock;

/// The limit on open files as it was before `raise_file_limit`.
static INHERITED: OnceLock<libc::rlimit> = OnceLock::new();

/// Raises the soft limit on open files to what the system allows. An app
/// opened from the desktop starts with 256, which open streams use up.
pub fn raise_file_limit() {
    // SAFETY: the struct is written by getrlimit before it is read.
    let mut held: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer names a live struct.
    let read = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut held) };
    if read != 0 || held.rlim_cur >= held.rlim_max {
        return;
    }
    let mut raised = held;
    raised.rlim_cur = most_files().map_or(held.rlim_max, |most| held.rlim_max.min(most));
    // SAFETY: the pointer names a live struct.
    if raised.rlim_cur > held.rlim_cur
        && unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0
    {
        let _ = INHERITED.set(held);
    }
}

/// The most files macOS lets one process hold, whatever its limit says.
#[cfg(target_os = "macos")]
fn most_files() -> Option<libc::rlim_t> {
    let mut most: libc::c_int = 0;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: the name is terminated, and the size is that of the value.
    let read = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut most).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (read == 0).then(|| libc::rlim_t::try_from(most).ok())?
}

#[cfg(not(target_os = "macos"))]
fn most_files() -> Option<libc::rlim_t> {
    None
}

/// Gives a child the limit this process was started with, since programs that
/// use `select` fail with more descriptors than they expect.
pub fn inherited_limits(command: &mut Command) {
    let Some(&held) = INHERITED.get() else {
        return;
    };
    // SAFETY: only setrlimit runs between fork and exec.
    unsafe {
        command.pre_exec(move || {
            libc::setrlimit(libc::RLIMIT_NOFILE, &held);
            Ok(())
        });
    }
}

/// Writes a line to stderr. A log on a full disk, or one nobody reads, is not
/// an error, where `eprintln!` would panic.
pub fn warn(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{line}");
}
