//! Reads and changes a project's repository through the git binary. Every path
//! it takes and returns is relative to the project folder, which may sit below
//! the top of the repository. Commands run from the top with the project's
//! prefix put back on, so a repository larger than the project is read only
//! where the project is.

mod ops;
mod parse;
mod status;
mod text;

pub use ops::{Checkout, Commit, HunkAction};
pub use text::lossy;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// How long a command may take, and how that reads in its error.
#[derive(Clone, Copy)]
struct Limit(Duration, &'static str);

/// A command that only reads.
const READ: Limit = Limit(Duration::from_secs(30), "30s");
/// A command that may run hooks.
const WRITE: Limit = Limit(Duration::from_secs(120), "2m0s");
/// A command that talks to another machine.
const REMOTE: Limit = Limit(Duration::from_secs(180), "3m0s");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No git binary is on PATH.
    Missing,
    /// The folder is not inside a repository.
    NotRepo,
    /// The hunk asked for is no longer in the diff.
    HunkMoved,
    /// A git command failed, with what it printed.
    Command { op: String, message: String },
    /// Refused or failed outside a git command.
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Missing => f.write_str("git is not installed"),
            Error::NotRepo => f.write_str("not a git repository"),
            Error::HunkMoved => f.write_str("that hunk has changed since it was shown"),
            Error::Command { op, message } => write!(f, "git {op}: {message}"),
            Error::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

fn other<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Other(message.into()))
}

/// Whether a git binary is on PATH.
pub fn available() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        std::fs::metadata(dir.join("git"))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// A project folder resolved against the repository holding it.
#[derive(Debug, Clone)]
pub struct Repo {
    /// The project folder.
    pub dir: PathBuf,
    /// The top of the working tree.
    pub top: PathBuf,
    /// The project relative to the top with a trailing slash, or empty when
    /// the project is the whole repository.
    pub prefix: String,
}

impl Repo {
    /// Resolves a folder to its repository.
    pub async fn open(cancel: &CancellationToken, dir: &Path) -> Result<Repo> {
        if !available() {
            return Err(Error::Missing);
        }
        let args = ["rev-parse", "--show-toplevel", "--show-prefix"];
        let out = match run(cancel, dir, READ, None, true, &args).await {
            Err(Error::Command { message, .. }) if message.contains("not a git repository") => {
                return Err(Error::NotRepo);
            }
            other => other?,
        };
        let out = lossy(&out);
        let mut lines = out.split('\n');
        let top = lines.next().unwrap_or_default();
        if top.is_empty() {
            return Err(Error::NotRepo);
        }
        Ok(Repo {
            dir: dir.to_path_buf(),
            top: PathBuf::from(top),
            prefix: lines.next().unwrap_or_default().to_string(),
        })
    }

    /// Runs a command that changes nothing, without taking optional locks, so
    /// a refresh never contends with a commit being made.
    async fn read(&self, cancel: &CancellationToken, args: &[&str]) -> Result<Vec<u8>> {
        run(cancel, &self.top, READ, None, true, args).await
    }

    async fn write(
        &self,
        cancel: &CancellationToken,
        stdin: Option<&[u8]>,
        args: &[&str],
    ) -> Result<Vec<u8>> {
        run(cancel, &self.top, WRITE, stdin, false, args).await
    }

    async fn remote(&self, cancel: &CancellationToken, args: &[&str]) -> Result<Vec<u8>> {
        run(cancel, &self.top, REMOTE, None, false, args).await
    }

    /// Turns a repository path into a project path, or None outside the project.
    fn local<'p>(&self, path: &'p str) -> Option<&'p str> {
        path.strip_prefix(self.prefix.as_str())
    }

    /// The pathspec that limits a command to the project.
    fn scope(&self) -> Vec<String> {
        if self.prefix.is_empty() {
            return Vec::new();
        }
        vec!["--".into(), self.prefix.clone()]
    }

    /// A pathspec naming project paths from the top of the repository.
    fn fulls(&self, paths: &[String]) -> Vec<String> {
        let full = paths.iter().map(|p| format!("{}{p}", self.prefix));
        std::iter::once("--".to_string()).chain(full).collect()
    }

    /// Resolves a project path to a file under the project folder, refusing
    /// one that climbs out of it.
    fn inside(&self, path: &str) -> Result<PathBuf> {
        let abs = PathBuf::from(gostd::path::join(&[&self.dir.to_string_lossy(), path]));
        if !abs.starts_with(&self.dir) {
            return other(format!("{path} is outside the project"));
        }
        Ok(abs)
    }
}

/// Creates a repository in a folder.
pub async fn init(cancel: &CancellationToken, dir: &Path) -> Result<()> {
    if !available() {
        return Err(Error::Missing);
    }
    run(cancel, dir, WRITE, None, false, &["init"]).await?;
    Ok(())
}

/// Joins fixed arguments with ones made at run time.
fn args<'a>(fixed: &[&'a str], more: &'a [String]) -> Vec<&'a str> {
    fixed
        .iter()
        .copied()
        .chain(more.iter().map(String::as_str))
        .collect()
}

/// Runs git in a folder. A failure carries what git printed, since that is the
/// only account of why.
async fn run(
    cancel: &CancellationToken,
    dir: &Path,
    limit: Limit,
    stdin: Option<&[u8]>,
    read_only: bool,
    args: &[&str],
) -> Result<Vec<u8>> {
    let failed = |message: String| Error::Command {
        op: args[0].to_string(),
        message,
    };
    if cancel.is_cancelled() {
        return Err(failed("context canceled".into()));
    }
    if let Err(e) = std::fs::metadata(dir) {
        return Err(failed(format!(
            "chdir {}: {}",
            dir.display(),
            gostd::errno(&e)
        )));
    }
    let mut cmd = tokio::process::Command::new("git");
    cmd.args(["-c", "color.ui=false", "-c", "core.quotePath=false"])
        .args(["-c", "advice.detachedHead=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", ":")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("LC_ALL", "C")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Stash clears untracked files with a pathspec of its own, which literal
    // pathspecs would turn into a file name that matches nothing.
    if args[0] == "stash" {
        cmd.env_remove("GIT_LITERAL_PATHSPECS");
    } else {
        cmd.env("GIT_LITERAL_PATHSPECS", "1");
    }
    if read_only {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    gostd::process::inherited_limits(cmd.as_std_mut());
    let mut child = cmd
        .spawn()
        .map_err(|e| failed(format!("fork/exec git: {}", gostd::errno(&e))))?;

    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (mut input, mut out, mut err) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let finished = {
        let feed = async {
            // Dropping the pipe is what tells git the input has ended.
            if let (Some(mut pipe), Some(data)) = (input.take(), stdin) {
                let _ = pipe.write_all(data).await;
            }
        };
        let drain_out = async {
            if let Some(pipe) = out.as_mut() {
                let _ = pipe.read_to_end(&mut stdout).await;
            }
        };
        let drain_err = async {
            if let Some(pipe) = err.as_mut() {
                let _ = pipe.read_to_end(&mut stderr).await;
            }
        };
        let work = async {
            tokio::join!(feed, drain_out, drain_err);
            child.wait().await
        };
        tokio::select! {
            status = work => Some(status),
            _ = tokio::time::sleep(limit.0) => {
                return other(format!("git {} took longer than {} and was stopped", args[0], limit.1));
            }
            _ = cancel.cancelled() => None,
        }
    };
    let why = match finished {
        Some(Ok(status)) if status.success() => return Ok(stdout),
        Some(Ok(status)) => match status.code() {
            Some(code) => format!("exit status {code}"),
            None => status.to_string(),
        },
        Some(Err(e)) => gostd::errno(&e),
        None => {
            let _ = child.kill().await;
            "signal: killed".to_string()
        }
    };
    let printed = clean_stderr(&lossy(&stderr));
    let printed = if printed.is_empty() {
        lossy(&stdout).trim().to_string()
    } else {
        printed
    };
    Err(failed(if printed.is_empty() { why } else { printed }))
}

/// Drops the hint lines git prints for a terminal and keeps the lines that say
/// what went wrong.
fn clean_stderr(s: &str) -> String {
    let lines = s.split('\n').map(str::trim);
    let kept: Vec<&str> = lines
        .filter(|l| !l.is_empty() && !l.starts_with("hint:"))
        .map(|l| l.strip_prefix("fatal: ").unwrap_or(l))
        .map(|l| l.strip_prefix("error: ").unwrap_or(l))
        .collect();
    kept.join("\n")
}
