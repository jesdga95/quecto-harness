//! The harness server: attach to one already running, or start one and own it
//! until the app quits.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// The address the server takes when none is configured.
const DEFAULT_LISTEN: &str = "127.0.0.1:7331";
const PROBE: Duration = Duration::from_secs(1);
const ENV_PROBE: Duration = Duration::from_secs(5);
/// How long a server has to finish its turns after SIGTERM.
const GRACE: Duration = Duration::from_secs(10);
const MARK: &str = "__QUECTO_ENV__";
/// Names a server started by an app, and that app. No app means it was told to stop.
const PID_FILE: &str = "server.pid";

/// The state folder's default name. A build with the other server takes its
/// own, so no two servers share one.
const STATE_FOLDER: &str = match option_env!("QUECTO_STATE_FOLDER") {
    Some(name) => name,
    None => ".quecto-harness-next",
};

/// The state folder the server and app share.
pub fn home() -> PathBuf {
    match std::env::var_os("QUECTO_HARNESS_HOME") {
        Some(dir) if !dir.is_empty() => dir.into(),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(STATE_FOLDER),
    }
}

/// The server binary: `QUECTO_HARNESS_SERVER`, else the bundle's resources,
/// else beside this executable.
pub fn binary() -> PathBuf {
    if let Some(path) = std::env::var_os("QUECTO_HARNESS_SERVER") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().unwrap_or(Path::new("."));
    let bundled = dir.join("../Resources/quecto-harness");
    if bundled.exists() {
        bundled
    } else {
        dir.join("quecto-harness")
    }
}

/// A port nothing holds, unless the configuration names an address of its
/// own. The server writes its default into the file, and that one belongs to
/// whichever server on this Mac got there first.
fn listen_args(home: &Path) -> Vec<String> {
    let named = std::fs::read(home.join("config.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|config| Some(config.get("listen")?.as_str()? != DEFAULT_LISTEN))
        .unwrap_or(false);
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
    match port {
        Ok(address) if !named => vec!["--listen".into(), address.to_string()],
        _ => Vec::new(),
    }
}

/// Starts the child with no signal blocked. A mask is inherited, and a server
/// that inherits one here may never reap its commands or take SIGTERM.
fn unblocked(command: &mut Command) -> &mut Command {
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        command.pre_exec(|| {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        })
    }
}

/// A shell that ends process `pid` when this process goes, however it goes:
/// its pipe from here closes with it. A second SIGTERM would cut the server's
/// turns short, so none follows a line down the pipe.
fn end_with_app(pid: i32) -> Option<std::process::Child> {
    let script = r#"read _ || kill -TERM "$0"; sleep 10; kill -KILL "$0""#;
    Command::new("/bin/sh")
        .args(["-c", script, &pid.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .inspect_err(|e| eprintln!("The server would outlive a crash: {e}"))
        .ok()
}

/// Splits `env -0` output printed between two markers.
fn parse_env(output: &str) -> Option<HashMap<String, String>> {
    let body = output.split(MARK).nth(1)?;
    let vars: HashMap<String, String> = body
        .split('\0')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    vars.get("PATH")
        .is_some_and(|p| !p.is_empty())
        .then_some(vars)
}

/// The environment the user's login shell sets up. An app opened from Finder
/// starts with a bare PATH, and the agent's shell tools need the full one.
pub fn login_env() -> HashMap<String, String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    login_env_from(&shell, ENV_PROBE).unwrap_or_default()
}

fn login_env_from(shell: &str, limit: Duration) -> Option<HashMap<String, String>> {
    let mut child = unblocked(&mut Command::new(shell))
        .args(["-ilc", &format!("printf {MARK}; env -0; printf {MARK}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0; 4096];
        // Stops at the second mark, since something the profile started may
        // hold the pipe open.
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&chunk[..n]),
            }
            if String::from_utf8_lossy(&out).matches(MARK).count() >= 2 {
                break;
            }
        }
        let _ = send.send(String::from_utf8_lossy(&out).into_owned());
    });
    let output = receive.recv_timeout(limit).ok();
    let _ = child.kill();
    let _ = child.wait();
    parse_env(&output?)
}

/// The host and port, and the path with its query, of an `http://` URL.
fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    Some(match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    })
}

/// Whether something answers the URL with success or a redirect.
pub fn reachable(url: &str) -> bool {
    let probe = || -> Option<u16> {
        let (authority, path) = split(url)?;
        let address = authority.to_socket_addrs().ok()?.next()?;
        let mut stream = TcpStream::connect_timeout(&address, PROBE).ok()?;
        stream.set_read_timeout(Some(PROBE)).ok()?;
        stream.set_write_timeout(Some(PROBE)).ok()?;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
        )
        .ok()?;
        let mut status = String::new();
        BufReader::new(stream).read_line(&mut status).ok()?;
        status.split_whitespace().nth(1)?.parse().ok()
    };
    probe().is_some_and(|status| (200..400).contains(&status))
}

/// The URL of a server already running over this state folder.
pub fn running(home: &Path) -> Option<String> {
    let url = std::fs::read_to_string(home.join("url")).ok()?;
    let url = url.trim();
    reachable(url).then(|| url.to_string())
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// Waits out a server whose app has quit or died. It still answers while it
/// ends its turns, then holds the state folder a moment longer.
fn let_leave(home: &Path) {
    let noted = std::fs::read_to_string(home.join(PID_FILE)).unwrap_or_default();
    let mut pids = noted
        .split_whitespace()
        .map_while(|p| p.parse::<i32>().ok());
    let (Some(server), Some(app)) = (pids.next(), pids.next()) else {
        return;
    };
    // A server that ended cleanly took its url file with it.
    if alive(app) || !home.join("url").exists() {
        return;
    }
    let deadline = Instant::now() + GRACE + PROBE;
    while alive(server) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
}

fn note_pids(home: &Path, server: i32, app: u32) {
    if let Err(e) = std::fs::write(home.join(PID_FILE), format!("{server} {app}")) {
        eprintln!("Could not note the server in {}: {e}", home.display());
    }
}

type Stopped = Box<dyn FnOnce(String) + Send>;

struct Child {
    pid: i32,
    home: PathBuf,
    exited: mpsc::Receiver<()>,
    stopping: Arc<AtomicBool>,
    /// The pipe to the shell that ends the server when this process goes.
    guard: Option<std::process::ChildStdin>,
}

/// What to say of a server that ended: how it ended, then the last of what it
/// wrote besides its request log, from where a Go panic starts if one did.
fn ended(code: Option<i32>, err: &str) -> String {
    let mut why = match code {
        Some(code) => format!("It exited with code {code}."),
        None => "It was stopped by a signal.".into(),
    };
    let said: Vec<&str> = err.lines().filter(|line| !is_request(line)).collect();
    let from = said
        .iter()
        .position(|l| l.starts_with("panic:") || l.starts_with("fatal error:"))
        .unwrap_or(said.len().saturating_sub(3));
    for line in said[from..].iter().take(3) {
        why.push('\n');
        why.push_str(line);
    }
    why
}

/// A request log line: date, time, method.
fn is_request(line: &str) -> bool {
    line.split_whitespace()
        .nth(2)
        .is_some_and(|w| matches!(w, "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"))
}

/// A server this app is connected to. One it started stops with it; one it
/// found running is left alone.
pub struct Server {
    pub url: String,
    child: Mutex<Option<Child>>,
}

impl Server {
    /// Attaches to a running server or starts `binary`. `stopped` hears why,
    /// if a server started here exits on its own.
    pub fn connect(
        home: &Path,
        binary: &Path,
        env: impl FnOnce() -> HashMap<String, String>,
        stopped: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        let_leave(home);
        match running(home) {
            Some(url) => Ok(Self {
                url,
                child: Mutex::new(None),
            }),
            None => Self::start(home, binary, env(), Box::new(stopped)),
        }
    }

    fn start(
        home: &Path,
        binary: &Path,
        env: HashMap<String, String>,
        stopped: Stopped,
    ) -> Result<Self, String> {
        let mut child = unblocked(&mut Command::new(binary))
            .arg("--no-open")
            .args(listen_args(home))
            .envs(env)
            // The login shell may not override the folder the app reads.
            .env("QUECTO_HARNESS_HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", binary.display()))?;
        let pid = child.id() as i32;
        let mut guard = end_with_app(pid);
        let pipe = guard.as_mut().and_then(|g| g.stdin.take());
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");

        // Both pipes are read to the end, so the server never blocks on one.
        let errors = Arc::new(Mutex::new(Vec::new()));
        let collect = errors.clone();
        let drain = thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(n @ 1..) = stderr.read(&mut chunk) {
                let mut held = collect.lock().unwrap();
                held.extend_from_slice(&chunk[..n]);
                let extra = held.len().saturating_sub(16 * 1024);
                held.drain(..extra);
            }
        });
        let (found, url) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.starts_with("http") {
                    let _ = found.send(line.trim().to_string());
                }
            }
        });

        let (exit, exited) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let (quit, up, said) = (stopping.clone(), started.clone(), errors.clone());
        let (failed, failure) = mpsc::channel();
        let noted = home.join(PID_FILE);
        thread::spawn(move || {
            let status = child.wait();
            let _ = std::fs::remove_file(&noted);
            // The pid may be another process's from here on.
            if let Some(mut guard) = guard {
                let _ = guard.kill();
                let _ = guard.wait();
            }
            // Give the last lines a moment to arrive.
            let deadline = Instant::now() + PROBE;
            while !drain.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let err = String::from_utf8_lossy(&said.lock().unwrap())
                .trim()
                .to_string();
            let code = status.ok().and_then(|s| s.code());
            let why = if up.load(Ordering::SeqCst) || err.is_empty() {
                ended(code, &err)
            } else {
                err
            };
            let _ = exit.send(());
            if !up.load(Ordering::SeqCst) {
                let _ = failed.send(why);
            } else if !quit.load(Ordering::SeqCst) {
                stopped(why);
            }
        });

        loop {
            if let Ok(url) = url.recv_timeout(Duration::from_millis(20)) {
                started.store(true, Ordering::SeqCst);
                // Noted here, since the server is what makes the folder.
                note_pids(home, pid, std::process::id());
                return Ok(Self {
                    url,
                    child: Mutex::new(Some(Child {
                        pid,
                        home: home.to_path_buf(),
                        exited,
                        stopping,
                        guard: pipe,
                    })),
                });
            }
            if let Ok(why) = failure.try_recv() {
                return Err(why);
            }
        }
    }

    /// Whether this app started the server.
    pub fn owned(&self) -> bool {
        self.child.lock().unwrap().is_some()
    }

    /// The session token carried in the URL.
    pub fn token(&self) -> Option<&str> {
        self.url.split_once("token=").map(|(_, t)| t)
    }

    /// Asks a server started here to stop and does not wait, for when the app
    /// is quitting. The server waits on this process's connections, so it ends
    /// only after the app has.
    pub fn release(&self) {
        let Some(child) = self.child.lock().unwrap().take() else {
            return;
        };
        child.stopping.store(true, Ordering::SeqCst);
        if child.exited.try_recv().is_ok() {
            return;
        }
        note_pids(&child.home, child.pid, 0);
        if let Some(mut guard) = child.guard {
            // A line tells the guard that the server has been asked already.
            let _ = writeln!(guard);
        }
        // SAFETY: as in `stop`.
        unsafe { libc::kill(child.pid, libc::SIGTERM) };
    }

    /// Sends SIGTERM to a server started here and waits for it to finish its
    /// turns, killing it if it is still up after ten seconds.
    pub fn stop(&self) {
        let Some(child) = self.child.lock().unwrap().take() else {
            return;
        };
        child.stopping.store(true, Ordering::SeqCst);
        // SAFETY: the pid is of a child this process has not yet reaped, or
        // the exit message is already waiting.
        unsafe {
            if child.exited.try_recv().is_err() {
                libc::kill(child.pid, libc::SIGTERM);
                if child.exited.recv_timeout(GRACE).is_err() {
                    libc::kill(child.pid, libc::SIGKILL);
                    let _ = child.exited.recv_timeout(PROBE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
