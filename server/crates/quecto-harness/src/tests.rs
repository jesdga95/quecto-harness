//! One server owns a state directory, and one a sessions directory.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// The server run as a child process. It does nothing unless the test binary
/// was started as one.
#[test]
fn helper_server() {
    let Ok(home) = std::env::var("QUECTO_TEST_STATE_DIR") else {
        return;
    };
    let args = ["--home", &home, "--listen", "127.0.0.1:0", "--no-open"].map(str::to_owned);
    match crate::run(&args) {
        Ok(()) => std::process::exit(0),
        Err(crate::Exit::Failed(e)) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
        Err(crate::Exit::Status(code)) => std::process::exit(code.into()),
    }
}

struct Owner(Child);

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The command that runs the helper over a state directory.
fn helper(home: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["tests::helper_server", "--exact", "--nocapture"])
        .env("QUECTO_TEST_STATE_DIR", home)
        .env_remove("QUECTO_HARNESS_HOME")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Reads the helper's output until it prints its address. False when it ends.
fn serving(child: &mut Child) -> bool {
    let out = BufReader::new(child.stdout.take().unwrap());
    out.lines()
        .map_while(Result::ok)
        .any(|line| line.contains("http://127.0.0.1:"))
}

/// A started server, or why it refused.
fn start(home: &Path) -> Result<Owner, String> {
    let mut child = helper(home).spawn().unwrap();
    if serving(&mut child) {
        return Ok(Owner(child));
    }
    let mut why = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut why)
        .unwrap();
    assert!(!child.wait().unwrap().success(), "{why}");
    assert!(!why.is_empty());
    Err(why)
}

#[test]
fn one_server_per_state_directory() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("state");
    let first = start(&home).unwrap();
    assert!(
        start(&home).is_err(),
        "two servers took one state directory"
    );
    drop(first);
    start(&home).unwrap();
}

#[test]
fn state_owners_cannot_share_sessions() {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let owner = start(first.path()).unwrap();
    std::os::unix::fs::symlink(
        first.path().join("sessions"),
        second.path().join("sessions"),
    )
    .unwrap();
    let why = start(second.path())
        .err()
        .expect("shared sessions were taken");
    assert!(why.contains("sessions directory"), "{why}");
    assert!(!why.contains("--home"), "{why}");
    drop(owner);
    start(second.path()).unwrap();
}

#[test]
fn sessions_may_resolve_to_the_state_home() {
    let home = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(home.path(), home.path().join("sessions")).unwrap();
    start(home.path()).unwrap();
}

#[test]
fn flags_are_read_as_go_reads_them() {
    let parse = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        crate::flags::parse(&args)
    };
    let Ok(Some(f)) = parse(&[
        "-listen=127.0.0.1:1",
        "--no-open",
        "--home",
        "/x",
        "y",
        "-z",
    ]) else {
        panic!("refused");
    };
    assert_eq!(
        (f.listen.as_str(), f.no_open, f.home.as_str()),
        ("127.0.0.1:1", true, "/x")
    );
    for bad in [
        &["--nope"][..],
        &["-listen"],
        &["-no-open=maybe"],
        &["---x"],
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert!(matches!(parse(&["--help"]), Ok(None)));
}

#[test]
fn only_this_machine_is_served() {
    for ok in ["127.0.0.1:8137", "localhost:1", "[::1]:80", "127.9.9.9:2"] {
        assert!(harness_http::loopback(ok), "{ok}");
    }
    for bad in [
        ":8137",
        "0.0.0.0:1",
        "[::]:1",
        "192.0.2.10:80",
        "example.com:80",
        "127.0.0.1",
    ] {
        assert!(!harness_http::loopback(bad), "{bad}");
    }
}

#[test]
fn what_is_not_text_is_refused_by_name() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let bad = || OsString::from_vec(b"/x\xff".to_vec());
    let refused = |e: crate::Exit| match e {
        crate::Exit::Failed(message) => message,
        crate::Exit::Status(code) => panic!("status {code}"),
    };
    let argument = crate::arguments([OsString::from("--home"), bad()].into_iter());
    assert!(refused(argument.err().unwrap()).contains("not valid UTF-8"));
    let home = crate::flags::env_home(Some(bad()));
    assert!(refused(home.err().unwrap()).contains("QUECTO_HARNESS_HOME"));
    assert!(matches!(crate::flags::env_home(None), Ok(h) if h.is_empty()));
}

#[test]
fn a_hangup_ignored_by_the_starter_stays_ignored() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let mut command = helper(dir.path());
    // SAFETY: only signal runs between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut server = Owner(command.spawn().unwrap());
    assert!(serving(&mut server.0));
    // SAFETY: kill takes plain numbers.
    unsafe { libc::kill(server.0.id().cast_signed(), libc::SIGHUP) };
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(server.0.try_wait().unwrap(), None, "the hangup ended it");
}

#[test]
fn a_log_that_cannot_be_written_does_not_stop_the_start() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sessions")).unwrap();
    // Skipping this file is logged.
    std::fs::write(
        dir.path().join("sessions/sess_aaaaaaaaaaaaaaaa.json"),
        "{bad",
    )
    .unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut server = Owner(helper(dir.path()).stderr(writer).spawn().unwrap());
    assert!(serving(&mut server.0), "it did not start");
}

#[test]
fn inherited_ignores_are_dropped() {
    let held = |signal| {
        // SAFETY: a null action only reads, into a struct that may be zeroed.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &mut action);
            action.sa_sigaction
        }
    };
    // SAFETY: no test here depends on these two.
    unsafe {
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        libc::signal(libc::SIGUSR1, libc::SIG_IGN);
    }
    crate::reset_signals();
    assert_eq!(held(libc::SIGQUIT), libc::SIG_DFL);
    assert_eq!(held(libc::SIGUSR1), libc::SIG_DFL);
}
