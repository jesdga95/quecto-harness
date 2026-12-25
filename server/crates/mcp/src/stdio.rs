//! A server run as a child process that speaks newline-delimited JSON-RPC on
//! its stdin and stdout.

use crate::Error;
use crate::jsonrpc::{MAX_FRAME, Message};
use mcp_types::StdioSpec;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio as Pipe};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// Where a server's stderr is kept.
pub(crate) type Log = Arc<Mutex<std::fs::File>>;

const TAIL: usize = 4096;
const GRACE: Duration = Duration::from_secs(2);

type Pending = (Vec<u8>, oneshot::Sender<std::io::Result<()>>);

pub(crate) struct Stdio {
    pid: i32,
    writes: mpsc::Sender<Pending>,
    /// Closes stdin, whether or not a write is waiting on the server.
    hang_up: CancellationToken,
    /// Cancelled once the output has ended and the process is reaped.
    done: CancellationToken,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    error: Option<Error>,
    closed: bool,
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts the process. It lives until `close`, whatever started it.
pub(crate) fn start(
    spec: &StdioSpec,
    log: Option<Log>,
) -> Result<(Stdio, mpsc::Receiver<Message>), Error> {
    let name = &spec.command;
    if name.is_empty() {
        return Err(Error::other("no command is set"));
    }
    let failed = |why: String| Error::other(format!("start {name}: {why}"));
    if !spec.dir.is_empty()
        && let Err(e) = std::fs::metadata(&spec.dir)
    {
        return Err(failed(format!("chdir {}: {}", spec.dir, gostd::errno(&e))));
    }
    let mut cmd = Command::new(name);
    cmd.args(&spec.args)
        .envs(spec.env.iter().filter_map(|v| v.split_once('=')))
        .stdin(Pipe::piped())
        .stdout(Pipe::piped())
        .stderr(Pipe::piped())
        .process_group(0);
    if !spec.dir.is_empty() {
        cmd.current_dir(&spec.dir);
    }
    gostd::process::inherited_limits(cmd.as_std_mut());
    let mut child = cmd.spawn().map_err(|e| {
        failed(
            if !name.contains('/') && e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "exec: {}: executable file not found in $PATH",
                    gostd::quote(name)
                )
            } else {
                format!("fork/exec {name}: {}", gostd::errno(&e))
            },
        )
    })?;
    let pid = child.id().and_then(|p| i32::try_from(p).ok()).unwrap_or(0);
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(failed("no pipes to the process".into()));
    };

    let (writes, mut queue) = mpsc::channel::<Pending>(16);
    let hang_up = CancellationToken::new();
    let closing = hang_up.clone();
    tokio::spawn(async move {
        loop {
            let (frame, ack) = tokio::select! {
                () = closing.cancelled() => return,
                next = queue.recv() => match next {
                    Some(next) => next,
                    None => return,
                },
            };
            let wrote = tokio::select! {
                () = closing.cancelled() => return,
                wrote = async {
                    stdin.write_all(&frame).await?;
                    stdin.flush().await
                } => wrote,
            };
            let _ = ack.send(wrote);
        }
    });

    let tail = Arc::new(Mutex::new(Vec::new()));
    let errors = tokio::spawn(copy_stderr(stderr, tail.clone(), log));

    let (frames, received) = mpsc::channel(64);
    let done = CancellationToken::new();
    let state = Arc::new(Mutex::new(State::default()));
    let (ended, end) = (done.clone(), state.clone());
    tokio::spawn(async move {
        read_lines(stdout, &frames).await;
        let status = child.wait().await;
        // A child of the server may hold stderr open after it has gone.
        let _ = tokio::time::timeout(GRACE, errors).await;
        {
            let mut state = held(&end);
            state.error = Some(if state.closed {
                Error::closed("")
            } else {
                let mut reason = "the server exited".to_owned();
                match status {
                    Ok(s) if !s.success() => reason += &format!(" ({})", exit_text(s)),
                    Ok(_) => {}
                    Err(e) => reason += &format!(" ({})", gostd::errno(&e)),
                }
                let line = last_line(&held(&tail));
                if !line.is_empty() {
                    reason += &format!(": {line}");
                }
                Error::closed(&reason)
            });
        }
        ended.cancel();
    });

    let server = Stdio {
        pid,
        writes,
        hang_up,
        done,
        state,
    };
    Ok((server, received))
}

impl Stdio {
    /// Writes one frame. A caller that stops waiting leaves the write to
    /// finish, so the server never reads half a frame.
    pub async fn send(&self, mut frame: Vec<u8>) -> Result<(), Error> {
        frame.push(b'\n');
        let (ack, wrote) = oneshot::channel();
        let sent = self.writes.send((frame, ack)).await.is_ok();
        let why = match (sent, wrote.await) {
            (true, Ok(Ok(()))) => return Ok(()),
            (true, Ok(Err(e))) => gostd::errno(&e),
            _ => "broken pipe".to_owned(),
        };
        // A server that has gone says more in its exit than the pipe does.
        if tokio::time::timeout(Duration::from_millis(100), self.done.cancelled())
            .await
            .is_ok()
        {
            return Err(self.error().unwrap_or_else(|| Error::closed("")));
        }
        Err(Error::other(format!("write to the server: {why}")))
    }

    pub fn error(&self) -> Option<Error> {
        held(&self.state).error.clone()
    }

    fn signal(&self, signal: i32) {
        if self.pid > 0 {
            // SAFETY: kill takes plain numbers. A negative one names the group.
            unsafe { libc::kill(-self.pid, signal) };
        }
    }

    /// Ends the process group: stdin first, then SIGTERM, then SIGKILL two
    /// seconds later if it is still there.
    pub async fn close(&self) {
        if std::mem::replace(&mut held(&self.state).closed, true) {
            self.done.cancelled().await;
            return;
        }
        self.hang_up.cancel();
        self.signal(libc::SIGTERM);
        if tokio::time::timeout(GRACE, self.done.cancelled())
            .await
            .is_err()
        {
            self.signal(libc::SIGKILL);
            // A process that left the group may still hold the output.
            let _ = tokio::time::timeout(GRACE, self.done.cancelled()).await;
        }
    }
}

/// Hands each complete line to the channel. A line past the frame limit is
/// skipped whole.
async fn read_lines(mut from: impl AsyncRead + Unpin, to: &mpsc::Sender<Message>) {
    let mut chunk = vec![0; 64 << 10];
    let mut line = Vec::new();
    let mut skipping = false;
    loop {
        let n = match from.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut rest = &chunk[..n];
        while let Some(at) = rest.iter().position(|b| *b == b'\n') {
            if !skipping {
                line.extend_from_slice(&rest[..at]);
                if line.len() <= MAX_FRAME {
                    deliver(&line, to).await;
                }
            }
            line.clear();
            skipping = false;
            rest = &rest[at + 1..];
        }
        if !skipping {
            line.extend_from_slice(rest);
            if line.len() > MAX_FRAME {
                line = Vec::new();
                skipping = true;
            }
        }
    }
    if !skipping {
        deliver(&line, to).await;
    }
}

async fn deliver(line: &[u8], to: &mpsc::Sender<Message>) {
    if let Some(m) = Message::read(line.trim_ascii()) {
        let _ = to.send(m).await;
    }
}

async fn copy_stderr(
    mut from: impl AsyncRead + Unpin,
    tail: Arc<Mutex<Vec<u8>>>,
    log: Option<Log>,
) {
    let mut chunk = [0; 4096];
    loop {
        let n = match from.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        {
            let mut tail = held(&tail);
            tail.extend_from_slice(&chunk[..n]);
            let over = tail.len().saturating_sub(TAIL);
            tail.drain(..over);
        }
        if let Some(log) = &log {
            let _ = held(log).write_all(&chunk[..n]);
        }
    }
}

/// The last line written that is not blank, which is usually why a server failed.
fn last_line(tail: &[u8]) -> String {
    tail.split(|b| *b == b'\n')
        .map(<[u8]>::trim_ascii)
        .rfind(|l| !l.is_empty())
        .map(|l| gostd::lossy(l).into_owned())
        .unwrap_or_default()
}

/// How a process ended, as "exit status 1" or "signal: killed".
fn exit_text(status: ExitStatus) -> String {
    let Some(signal) = status.signal() else {
        return format!("exit status {}", status.code().unwrap_or(-1));
    };
    let name = match signal {
        libc::SIGHUP => "hangup",
        libc::SIGINT => "interrupt",
        libc::SIGQUIT => "quit",
        libc::SIGILL => "illegal instruction",
        libc::SIGTRAP => "trace/breakpoint trap",
        libc::SIGABRT => "aborted",
        libc::SIGBUS => "bus error",
        libc::SIGFPE => "floating point exception",
        libc::SIGKILL => "killed",
        libc::SIGSEGV => "segmentation fault",
        libc::SIGPIPE => "broken pipe",
        libc::SIGALRM => "alarm clock",
        libc::SIGTERM => "terminated",
        _ => return format!("signal: signal {signal}"),
    };
    let core = if status.core_dumped() {
        " (core dumped)"
    } else {
        ""
    };
    format!("signal: {name}{core}")
}
