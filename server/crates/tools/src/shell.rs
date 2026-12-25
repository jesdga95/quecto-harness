//! bash: one command in its own process group, both its streams in one pipe.

use crate::args::{decode, read};
use crate::bytes::lossy;
use crate::truncate::Collected;
use crate::{Outcome, Runner};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe::Receiver;
use tokio::process::{Child, Command};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};
use tokio_util::sync::CancellationToken;

/// Keeps colour codes and pagers out of the output, and stops git waiting on an
/// editor nobody can type into.
const PLAIN_ENV: [(&str, &str); 5] = [
    ("NO_COLOR", "1"),
    ("TERM", "dumb"),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("GIT_EDITOR", "true"),
];

/// How long a group has to end after SIGTERM before SIGKILL, and how long its
/// pipe is read once the shell is gone or was told to stop.
const GRACE: Duration = Duration::from_secs(2);

/// The longest piece of output handed on at once. A longer line arrives as
/// several pieces.
pub(crate) const MAX_LINE: usize = 64 << 10;

args! {
    pub struct RunShellArgs("tools.RunShellArgs") {
        pub command: String => "command",
        /// A short plain account of the command, shown to the person asked to
        /// allow it.
        pub description: String => "description",
        pub timeout_s: Option<i64> => "timeout_s",
        /// Starts the command and returns at once, with no deadline.
        pub background: bool => "background",
    }
}

/// Receives each line of output as it arrives, without its newline.
pub type OnLine = Box<dyn FnMut(&str) + Send>;

/// How a command ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Exit {
    /// The exit code, or -1 when a signal ended it.
    pub code: i32,
    pub signal: Option<i32>,
    /// Its own deadline cut it short.
    pub timed_out: bool,
    /// The caller's token was cancelled.
    pub stopped: bool,
}

/// A command that was started. It runs, and is reaped, whether or not anyone
/// waits for it.
pub struct Proc {
    pid: i32,
    timeout: Duration,
    output: Arc<Mutex<Collected>>,
    spill: Option<String>,
    keep: AtomicBool,
    note: Mutex<String>,
    ended: watch::Receiver<Option<Exit>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Runner {
    /// Runs one command in the project root and returns its output with an exit
    /// code line. Each call is a new shell.
    pub async fn run_shell(
        &self,
        cancel: &CancellationToken,
        raw: &str,
    ) -> Result<Outcome, String> {
        let args: RunShellArgs = decode("bash", raw)?;
        let deadline = !args.background;
        let p = self.start(cancel, &args, None, deadline)?;
        let exit = p.wait().await;
        Ok(p.result(self.output_limit, exit))
    }

    /// Starts a background command, which has no deadline and keeps its output
    /// file.
    pub fn spawn_shell(
        &self,
        cancel: &CancellationToken,
        args: &RunShellArgs,
        on_line: Option<OnLine>,
    ) -> Result<Proc, String> {
        let p = self.start(cancel, args, on_line, false)?;
        p.keep();
        Ok(p)
    }

    /// Starts a command with no deadline of its own, for a caller that enforces
    /// the timeout itself and may move the command to the background instead.
    pub fn watch_shell(
        &self,
        cancel: &CancellationToken,
        args: &RunShellArgs,
        on_line: Option<OnLine>,
    ) -> Result<Proc, String> {
        self.start(cancel, args, on_line, false)
    }

    /// How long a call would be given. Arguments that do not decode take what
    /// was read of them, as running them would.
    pub fn shell_timeout(&self, raw: &str) -> Duration {
        self.timeout_of(&read(raw, false).0)
    }

    /// Whether a call asks to run in the background.
    pub fn shell_background(&self, raw: &str) -> bool {
        read::<RunShellArgs>(raw, false).0.background
    }

    /// What a call asked for, held between a second and the longest allowed.
    pub fn timeout_of(&self, args: &RunShellArgs) -> Duration {
        match args.timeout_s {
            None => self.timeout,
            Some(s) => {
                Duration::from_secs(u64::try_from(s).unwrap_or(0).max(1)).min(self.max_timeout)
            }
        }
    }

    fn start(
        &self,
        cancel: &CancellationToken,
        args: &RunShellArgs,
        on_line: Option<OnLine>,
        deadline: bool,
    ) -> Result<Proc, String> {
        if args.command.trim().is_empty() {
            return Err("bash needs a command".to_owned());
        }
        let limit = self.timeout_of(args);
        let failed = |e: io::Error| {
            if e.kind() == io::ErrorKind::NotFound && !self.shell.contains('/') {
                let shell = gostd::quote(&self.shell);
                return format!("bash: exec: {shell}: executable file not found in $PATH");
            }
            format!("bash: {}", gostd::op_error("fork/exec", &self.shell, &e))
        };
        let (reader, writer) = io::pipe().map_err(failed)?;
        let reader = Receiver::from_owned_fd(OwnedFd::from(reader)).map_err(failed)?;
        let mut command = Command::new(&self.shell);
        command
            .args(["-c", &args.command])
            .current_dir(&self.root)
            .envs(PLAIN_ENV)
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(failed)?)
            .stderr(writer)
            .process_group(0);
        gostd::process::inherited_limits(command.as_std_mut());
        let child = command.spawn().map_err(failed)?;
        // The pipe ends only when every copy of its write end is closed.
        drop(command);

        let (spill, file) = open_spill(&self.spill).unzip();
        let output = Arc::new(Mutex::new(Collected::new(self.output_limit, file)));
        let pid = child.id().map_or(0, u32::cast_signed);
        let (tell, ended) = watch::channel(None);
        let watched = Watched {
            pid,
            child,
            deadline: deadline.then(|| Instant::now() + limit),
            cancel: cancel.clone(),
        };
        let pump = Pump {
            output: output.clone(),
            on_line,
            line: Vec::new(),
            split: false,
        };
        tokio::spawn(async move {
            let _ = tell.send(Some(watched.run(reader, pump).await));
        });
        Ok(Proc {
            pid,
            timeout: limit,
            output,
            spill,
            keep: AtomicBool::new(false),
            note: Mutex::new(String::new()),
            ended,
        })
    }
}

impl Proc {
    /// The process group the command runs in.
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Where the whole output is written, or None when nothing keeps it.
    pub fn spill_path(&self) -> Option<&str> {
        self.spill.as_deref()
    }

    /// How many bytes the command has printed.
    pub fn total(&self) -> usize {
        lock(&self.output).total
    }

    /// The output so far, cut to limit bytes.
    pub fn output(&self, limit: usize) -> (String, bool) {
        lock(&self.output).render(limit)
    }

    /// Waits for the command to end and its output to be read. Any number of
    /// callers may wait, and one that is dropped changes nothing.
    pub async fn wait(&self) -> Exit {
        let mut ended = self.ended.clone();
        let exit = ended.wait_for(Option::is_some).await;
        exit.ok().and_then(|e| *e).unwrap_or(Exit {
            code: -1,
            ..Exit::default()
        })
    }

    /// Ends the command's process group, with SIGKILL two seconds later for what
    /// is left of it.
    pub fn stop(&self) -> Result<(), String> {
        end_group(self.pid).map_err(|e| gostd::errno(&e))
    }

    /// Ends the command and has its result say why.
    pub fn stop_because(&self, note: &str) -> Result<(), String> {
        note.clone_into(&mut lock(&self.note));
        self.stop()
    }

    /// Marks the saved output as wanted whatever its size, which a command moved
    /// to the background needs, since the panel opens it.
    pub fn keep(&self) {
        self.keep.store(true, Ordering::Relaxed);
    }

    /// What the command printed once it has ended, in the shape the model reads.
    pub fn result(&self, limit: usize, exit: Exit) -> Outcome {
        let (mut out, truncated) = self.output(limit);
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += &self.saved(truncated);
        if exit.timed_out {
            let seconds = self.timeout.as_secs();
            out += &format!("\ncommand timed out after {seconds}s and was killed\n");
        }
        let mut exit_code = None;
        if exit.stopped {
            let note = lock(&self.note);
            out += &format!("\n{}\n", if note.is_empty() { "stopped" } else { &note });
        } else {
            exit_code = Some(exit.code);
            out += &match exit.code {
                0.. => format!("\nexit code: {}\n", exit.code),
                _ => format!(
                    "\nexit code: killed by signal {}\n",
                    exit.signal.map_or("unknown".to_owned(), signal_name)
                ),
            };
        }
        out.truncate(out.trim_end_matches('\n').len());
        Outcome {
            output: out,
            exit_code,
            truncated,
            bytes: self.total(),
            ..Outcome::default()
        }
    }

    /// Names the saved output, or removes it when nothing needs it.
    fn saved(&self, truncated: bool) -> String {
        let Some(path) = &self.spill else {
            return String::new();
        };
        let output = lock(&self.output);
        let whole = !output.spill_failed;
        if !self.keep.load(Ordering::Relaxed) && !(truncated && whole) {
            let _ = fs::remove_file(path);
            return String::new();
        }
        let saved = output.spilled;
        let what = if saved < output.total {
            format!("the first {saved} bytes of the output are")
        } else {
            format!("the whole output, {saved} bytes, is")
        };
        format!("\n{what} saved to {path}: read it with offset and limit, or grep it\n")
    }
}

/// Starts the file a command's whole output is saved to. A folder that cannot be
/// made saves nothing.
fn open_spill(dir: &str) -> Option<(String, File)> {
    if dir.is_empty() {
        return None;
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .ok()?;
    for _ in 0..100 {
        let n = u32::from_ne_bytes(gostd::random());
        let path = gostd::path::join(&[dir, &format!("bash-{n}.txt")]);
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match made {
            Ok(file) => return Some((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

/// The running command and what may end it early.
struct Watched {
    pid: i32,
    child: Child,
    deadline: Option<Instant>,
    cancel: CancellationToken,
}

impl Watched {
    async fn run(mut self, reader: Receiver, pump: Pump) -> Exit {
        let close = CancellationToken::new();
        let pumping = tokio::spawn(pump.run(reader, close.clone()));

        let deadline = self.deadline;
        let past = async move {
            match deadline {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        let ended = tokio::select! {
            status = self.child.wait() => Some(status),
            () = self.cancel.cancelled() => None,
            () = past => None,
        };
        let (status, patience) = match ended {
            Some(status) => (status, Instant::now() + GRACE),
            None => {
                let _ = end_group(self.pid);
                let patience = Instant::now() + GRACE;
                let status = match timeout_at(patience, self.child.wait()).await {
                    Ok(status) => status,
                    Err(_) => {
                        let _ = self.child.start_kill();
                        close.cancel();
                        self.child.wait().await
                    }
                };
                (status, patience)
            }
        };
        // A process the command left behind may hold the pipe open for good.
        let mut pumping = pumping;
        if timeout_at(patience, &mut pumping).await.is_err() {
            close.cancel();
            let _ = pumping.await;
        }

        let status: Option<ExitStatus> = status.ok();
        let stopped = self.cancel.is_cancelled();
        Exit {
            code: status.and_then(|s| s.code()).unwrap_or(-1),
            signal: status.and_then(|s| s.signal()),
            timed_out: !stopped && deadline.is_some_and(|at| Instant::now() >= at),
            stopped,
        }
    }
}

/// Reads a command's output to its end, so a child never blocks on a full pipe.
struct Pump {
    output: Arc<Mutex<Collected>>,
    on_line: Option<OnLine>,
    /// The line read so far.
    line: Vec<u8>,
    /// The piece before was cut at the longest a piece may be.
    split: bool,
}

impl Pump {
    async fn run(mut self, mut from: Receiver, close: CancellationToken) {
        let mut buf = vec![0; 32 << 10];
        loop {
            let read = tokio::select! {
                biased;
                () = close.cancelled() => break,
                read = from.read(&mut buf) => read,
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(n) => self.take(&buf[..n]),
            }
        }
        if !self.line.is_empty() {
            self.pass();
        }
        // A finished command is listed for the life of the server, so its file
        // is closed here.
        lock(&self.output).spill = None;
    }

    fn take(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let room = MAX_LINE - self.line.len();
            let window = &bytes[..bytes.len().min(room)];
            let end = memchr::memchr(b'\n', window).map(|i| i + 1);
            let n = end.unwrap_or(window.len());
            self.line.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if end.is_some() {
                self.pass();
                self.split = false;
            } else if self.line.len() == MAX_LINE {
                self.pass();
                self.split = true;
            }
        }
    }

    /// Keeps a piece as it was printed and hands it on without its newline. The
    /// newline that ends a split line is not a line of its own.
    fn pass(&mut self) {
        lock(&self.output).push(&self.line);
        if let Some(on_line) = &mut self.on_line
            && !(self.split && self.line == b"\n")
        {
            let line = self.line.strip_suffix(b"\n").unwrap_or(&self.line);
            on_line(&lossy(line.strip_suffix(b"\r").unwrap_or(line)));
        }
        self.line.clear();
    }
}

/// Asks a process group to end, and kills what is left of it later.
fn end_group(pid: i32) -> io::Result<()> {
    signal_group(pid, libc::SIGTERM)?;
    let kill = move || {
        let _ = signal_group(pid, libc::SIGKILL);
    };
    // A caller outside the runtime gets a thread to wait on.
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn(async move {
            sleep(GRACE).await;
            kill();
        })),
        Err(_) => drop(std::thread::spawn(move || {
            std::thread::sleep(GRACE);
            kill();
        })),
    }
    Ok(())
}

/// Signals a whole group. One that has already gone is not a failure.
fn signal_group(pid: i32, signal: i32) -> io::Result<()> {
    if pid <= 0 {
        return Ok(());
    }
    // SAFETY: kill takes no pointers.
    if unsafe { libc::kill(-pid, signal) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        e => Err(e),
    }
}

#[cfg(target_os = "macos")]
const SIGNALS: [&str; 31] = [
    "hangup",
    "interrupt",
    "quit",
    "illegal instruction",
    "trace/BPT trap",
    "abort trap",
    "EMT trap",
    "floating point exception",
    "killed",
    "bus error",
    "segmentation fault",
    "bad system call",
    "broken pipe",
    "alarm clock",
    "terminated",
    "urgent I/O condition",
    "suspended (signal)",
    "suspended",
    "continued",
    "child exited",
    "stopped (tty input)",
    "stopped (tty output)",
    "I/O possible",
    "cputime limit exceeded",
    "filesize limit exceeded",
    "virtual timer expired",
    "profiling timer expired",
    "window size changes",
    "information request",
    "user defined signal 1",
    "user defined signal 2",
];
#[cfg(not(target_os = "macos"))]
const SIGNALS: [&str; 31] = [
    "hangup",
    "interrupt",
    "quit",
    "illegal instruction",
    "trace/breakpoint trap",
    "aborted",
    "bus error",
    "floating point exception",
    "killed",
    "user defined signal 1",
    "segmentation fault",
    "user defined signal 2",
    "broken pipe",
    "alarm clock",
    "terminated",
    "stack fault",
    "child exited",
    "continued",
    "stopped (signal)",
    "stopped",
    "stopped (tty input)",
    "stopped (tty output)",
    "urgent I/O condition",
    "CPU time limit exceeded",
    "file size limit exceeded",
    "virtual timer expired",
    "profiling timer expired",
    "window changed",
    "I/O possible",
    "power failure",
    "bad system call",
];

fn signal_name(n: i32) -> String {
    let name = usize::try_from(n - 1).ok().and_then(|i| SIGNALS.get(i));
    name.map_or_else(|| format!("signal {n}"), |s| (*s).to_owned())
}

#[cfg(test)]
mod closing {
    use super::*;

    #[tokio::test]
    async fn a_finished_command_holds_no_file_open() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let mut runner = Runner::new(root, &config::Config::default()).unwrap();
        runner.spill_to(&format!("{root}/spill"));
        let args = RunShellArgs {
            command: "echo kept".to_owned(),
            ..RunShellArgs::default()
        };
        let p = runner
            .spawn_shell(&CancellationToken::new(), &args, None)
            .unwrap();
        let exit = p.wait().await;
        assert!(lock(&p.output).spill.is_none());
        let out = p.result(30_000, exit).output;
        assert!(out.contains("the whole output, 5 bytes, is saved"), "{out}");
    }
}
