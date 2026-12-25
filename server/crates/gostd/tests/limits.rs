//! A binary of its own, since a limit belongs to the whole process.

use std::process::Command;

fn soft_limit() -> libc::rlim_t {
    // SAFETY: the struct is written before it is read.
    unsafe {
        let mut held: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut held), 0);
        held.rlim_cur
    }
}

#[test]
fn the_file_limit_is_raised_and_children_keep_the_old_one() {
    // SAFETY: the struct is written before it is read.
    unsafe {
        let mut held: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut held), 0);
        held.rlim_cur = 256;
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &held), 0);
    }
    gostd::process::raise_file_limit();
    assert!(soft_limit() > 256);
    let mut child = Command::new("/bin/sh");
    child.args(["-c", "ulimit -n"]);
    gostd::process::inherited_limits(&mut child);
    let out = child.output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "256");
}
