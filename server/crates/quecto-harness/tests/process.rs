//! The built binary under signals: a repeated one ends it, and a stop leaves
//! nothing it started running. These run only when asked for.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_quecto-harness");

struct Server {
    child: Child,
    url: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(home: &Path, listen: &str) -> Server {
        Server::spawn(&mut Command::new(BIN), home, listen)
    }

    fn spawn(command: &mut Command, home: &Path, listen: &str) -> Server {
        let mut child = command
            .args(["--no-open", "--listen", listen])
            .env("QUECTO_HARNESS_HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let url = url.trim().to_owned();
        assert!(url.starts_with("http://"), "no URL: {url:?}");
        Server { child, url }
    }

    fn address(&self) -> &str {
        let rest = self.url.strip_prefix("http://").unwrap();
        rest.split('/').next().unwrap()
    }

    fn send(&self, method: &str, path: &str, body: &str) -> TcpStream {
        let token = self.url.split("token=").nth(1).unwrap();
        let mut stream = TcpStream::connect(self.address()).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
            self.address(),
            body.len()
        )
        .unwrap();
        stream
    }

    fn signal(&self, name: &str) {
        signal(self.child.id(), name);
    }

    fn exits_within(&mut self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if self.child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

fn signal(pid: u32, name: &str) -> bool {
    Command::new("kill")
        .args([format!("-{name}"), pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
#[ignore = "sends signals to the server it starts"]
fn a_second_interrupt_ends_it_at_once() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["INT", "TERM", "HUP"] {
        let mut server = Server::start(dir.path(), "127.0.0.1:0");
        // An open stream holds the first stop for the whole drain.
        let mut stream = server.send("GET", "/api/events/sessions", "");
        stream.read_exact(&mut [0; 12]).unwrap();
        server.signal(name);
        std::thread::sleep(Duration::from_millis(500));
        server.signal(name);
        assert!(server.exits_within(Duration::from_secs(2)), "{name}");
    }
}

#[test]
#[ignore = "sends signals to the server it starts"]
fn a_stop_leaves_no_probed_server_running() {
    for name in ["INT", "TERM", "HUP"] {
        let dir = tempfile::tempdir().unwrap();
        let mut server = Server::start(&dir.path().join("home"), "127.0.0.1:0");
        let held = dir.path().join("pid");
        let script = format!("echo $$ > {}; exec sleep 60", held.display());
        let body = format!(r#"{{"name":"s","command":"sh","args":["-c","{script}"]}}"#);
        let _probe = server.send("POST", "/api/mcp/probe", &body);
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid: u32 = loop {
            let text = std::fs::read_to_string(&held).unwrap_or_default();
            if let Ok(pid) = text.trim().parse() {
                break pid;
            }
            assert!(Instant::now() < deadline, "the probe did not start");
            std::thread::sleep(Duration::from_millis(10));
        };
        server.signal(name);
        assert!(server.exits_within(Duration::from_secs(15)), "{name}");
        let alive = signal(pid, "0");
        if alive {
            signal(pid, "KILL");
        }
        assert!(!alive, "{name} left the server running");
    }
}

#[test]
#[ignore = "sends signals to the server it starts"]
fn a_stop_blocked_by_its_parent_still_ends_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(BIN);
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        command.pre_exec(|| {
            let mut all = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::sigprocmask(libc::SIG_SETMASK, &all, std::ptr::null_mut());
            Ok(())
        });
    }
    let mut server = Server::spawn(&mut command, dir.path(), "127.0.0.1:0");
    server.signal("TERM");
    assert!(server.exits_within(Duration::from_secs(15)));
}

#[test]
#[ignore = "sends signals to the server it starts"]
fn a_stop_closes_servers_and_streams_side_by_side() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    // A model that lists one model and never answers a turn.
    let model = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", model.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for mut stream in model.incoming().map_while(Result::ok) {
            let mut read = [0; 4096];
            let n = stream.read(&mut read).unwrap_or(0);
            if read[..n].starts_with(b"GET") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\nConnection: close\r\n\r\n{\"data\":[{\"id\":\"m\"}]}",
                );
            }
            held.push(stream);
        }
    });
    let project = dir.path().display();
    let config = format!(
        r#"{{"listen":"127.0.0.1:8137","projects":["{project}"],"agent":"agt_aaaaaaaaaaaaaaaa","agents":[{{"id":"agt_aaaaaaaaaaaaaaaa","name":"Main","enabled":true,"url":"{url}","protocol":"chat","model":"m"}}]}}"#
    );
    std::fs::write(home.join("config.json"), config).unwrap();
    let mut server = Server::start(&home, "127.0.0.1:0");
    let answer = |mut stream: TcpStream| {
        let mut read = [0; 4096];
        let n = stream.read(&mut read).unwrap();
        String::from_utf8_lossy(&read[..n]).into_owned()
    };
    // An MCP server that ignores SIGTERM and never says it is ready.
    let held = dir.path().join("pid");
    let script = format!("trap '' TERM; echo $$ > {}; exec sleep 60", held.display());
    let servers = format!(
        r#"{{"servers":[{{"name":"s","command":"sh","args":["-c","{script}"],"enabled":true}}]}}"#
    );
    answer(server.send("PUT", "/api/mcp", &servers));
    let created = answer(server.send(
        "POST",
        "/api/sessions",
        &format!(r#"{{"project":"{project}"}}"#),
    ));
    let id = created
        .split(r#""id":""#)
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    answer(server.send(
        "POST",
        &format!("/api/sessions/{id}/message"),
        r#"{"text":"go"}"#,
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    let pid: u32 = loop {
        let text = std::fs::read_to_string(&held).unwrap_or_default();
        if let Ok(pid) = text.trim().parse() {
            break pid;
        }
        assert!(Instant::now() < deadline, "the MCP server did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    let _stream = server.send("GET", "/api/events/sessions", "");
    std::thread::sleep(Duration::from_millis(200));
    server.signal("TERM");
    // One after the other these take 7 s or more.
    assert!(server.exits_within(Duration::from_secs(6)));
    assert!(!signal(pid, "0"), "the MCP server is still running");
}
