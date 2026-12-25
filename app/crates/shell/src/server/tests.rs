use std::os::unix::fs::PermissionsExt;

use super::*;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("qh-shell-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn login_environment_is_read_between_the_marks() {
    let output = format!("noise{MARK}PATH=/a:/b\0A=x=y\0\0{MARK}more");
    let env = parse_env(&output).unwrap();
    assert_eq!(env["PATH"], "/a:/b");
    assert_eq!(env["A"], "x=y");
    assert!(parse_env(&format!("{MARK}A=1\0{MARK}")).is_none());
    assert!(parse_env("nothing").is_none());
}

#[test]
fn a_real_shell_reports_a_path() {
    let env = login_env_from("/bin/sh", ENV_PROBE).unwrap();
    assert!(env.contains_key("PATH"));
}

#[test]
fn a_hung_shell_is_given_up_on() {
    let dir = Temp::new("hung");
    let shell = dir.script("shell", "sleep 30");
    let start = Instant::now();
    assert!(login_env_from(shell.to_str().unwrap(), Duration::from_millis(200)).is_none());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_server_that_fails_reports_what_it_said() {
    let dir = Temp::new("fails");
    let bin = dir.script("server", "echo 'Listen on 127.0.0.1:1: in use' >&2; exit 1");
    let got = Server::connect(&dir.0, &bin, HashMap::new, |_| {});
    assert_eq!(got.err().unwrap(), "Listen on 127.0.0.1:1: in use");
    let missing = Server::connect(&dir.0, &dir.0.join("none"), HashMap::new, |_| {});
    assert!(missing.err().unwrap().starts_with("Could not start "));
}

#[test]
fn a_started_server_is_stopped_and_a_crash_is_heard() {
    let dir = Temp::new("stops");
    let bin = dir.script(
        "server",
        "echo http://127.0.0.1:9/?token=abc; exec sleep 60",
    );
    let server = Server::connect(&dir.0, &bin, HashMap::new, |_| panic!("asked to stop")).unwrap();
    assert!(server.owned());
    assert_eq!(server.token(), Some("abc"));
    let start = Instant::now();
    server.stop();
    assert!(start.elapsed() < Duration::from_secs(5));

    let bin = dir.script(
        "crash",
        "echo http://127.0.0.1:9/; sleep 0.2; echo boom >&2; exit 3",
    );
    let (send, heard) = mpsc::channel();
    let _server = Server::connect(&dir.0, &bin, HashMap::new, move |why| {
        let _ = send.send(why);
    })
    .unwrap();
    assert_eq!(
        heard.recv_timeout(Duration::from_secs(5)).unwrap(),
        "It exited with code 3.\nboom"
    );
}

/// Runs against a real server binary given in `QUECTO_HARNESS_SERVER`, over a
/// temporary state folder and a free port.
#[test]
fn the_go_server_starts_is_attached_to_and_stops() {
    let Some(binary) = std::env::var_os("QUECTO_HARNESS_SERVER").map(PathBuf::from) else {
        eprintln!("Skipped: QUECTO_HARNESS_SERVER is not set");
        return;
    };
    let dir = Temp::new("go");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    std::fs::write(
        dir.0.join("config.json"),
        format!("{{\"listen\":\"127.0.0.1:{port}\"}}"),
    )
    .unwrap();

    let first = Server::connect(&dir.0, &binary, login_env, |_| {}).unwrap();
    assert!(first.owned());
    assert!(reachable(&first.url), "{}", first.url);
    let second = Server::connect(&dir.0, &binary, HashMap::new, |_| {}).unwrap();
    assert!(!second.owned());
    assert_eq!(second.url, first.url);
    second.stop();
    assert!(reachable(&first.url), "an attached server is left running");
    first.stop();
    assert!(!reachable(&first.url));
    assert!(!dir.0.join("url").exists(), "the server shut down cleanly");
}

#[test]
fn the_default_address_written_by_the_server_is_not_taken() {
    let home = Temp::new("listen");
    let config = home.0.join("config.json");
    assert_eq!(listen_args(&home.0)[0], "--listen");
    std::fs::write(&config, r#"{"listen":"127.0.0.1:7331"}"#).unwrap();
    assert_eq!(listen_args(&home.0)[0], "--listen");
    std::fs::write(&config, r#"{"listen":"127.0.0.1:9000"}"#).unwrap();
    assert!(listen_args(&home.0).is_empty());
}

#[test]
fn a_dead_server_is_described_without_its_request_log() {
    let log = "2026/01/02 15:04:05 GET /api/state 200 1ms\n\
               2026/01/02 15:04:06 POST /api/chat 200 2s\n";
    assert_eq!(ended(None, log), "It was stopped by a signal.");
    let log = format!("{log}panic: nil map\n\ngoroutine 1 [running]:\nmain.main()\n");
    assert_eq!(
        ended(Some(2), &log),
        "It exited with code 2.\npanic: nil map\n\ngoroutine 1 [running]:"
    );
}

#[test]
fn a_blocked_signal_does_not_reach_the_child() {
    // SAFETY: the mask is this thread's own, and is put back.
    let old = unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut block);
        libc::sigaddset(&mut block, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &block, &mut old);
        old
    };
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "kill -TERM $$; exit 0"]);
    let status = super::unblocked(&mut command).status();
    // SAFETY: restores the mask read above.
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut()) };
    assert!(!status.expect("sh runs").success());
}

#[test]
fn the_login_shell_is_not_given_a_blocked_signal() {
    let dir = Temp::new("mask");
    // A profile that ends a helper of its own and waits for it.
    let body = format!("sleep 30 &\nkill $!\nwait\nprintf '{MARK}PATH=/a\\0{MARK}'");
    let shell = dir.script("shell", &body);
    // SAFETY: the mask is this thread's own, and is put back.
    let old = unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut block);
        libc::sigaddset(&mut block, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &block, &mut old);
        old
    };
    let env = login_env_from(shell.to_str().unwrap(), Duration::from_secs(5));
    // SAFETY: restores the mask read above.
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut()) };
    assert_eq!(env.expect("the profile ends")["PATH"], "/a");
}

#[test]
fn a_server_on_its_way_out_is_not_attached_to() {
    let dir = Temp::new("leaving");
    // Answers for as long as the url file names it.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 512]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let slow = dir.script(
        "slow",
        &format!(
            "trap 'sleep 1; rm \"$QUECTO_HARNESS_HOME/url\"; exit 0' TERM\n\
             echo {url} > \"$QUECTO_HARNESS_HOME/url\"; echo {url}\n\
             while :; do sleep 0.1; done"
        ),
    );
    let first = Server::connect(&dir.0, &slow, HashMap::new, |_| {}).unwrap();
    first.release();
    let next = dir.script("next", "echo http://127.0.0.1:9/; exec sleep 60");
    let second = Server::connect(&dir.0, &next, HashMap::new, |_| {}).unwrap();
    assert!(second.owned(), "attached to {}", second.url);
    second.stop();
}
