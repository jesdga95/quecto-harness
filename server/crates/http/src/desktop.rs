//! The programs of the desktop the server runs on: its file dialog, its file
//! manager, its clipboard and its browser.

use engine_api::Boxed;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickError {
    /// The host has no chooser installed.
    NoDialog,
    Failed(String),
}

impl std::fmt::Display for PickError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PickError::NoDialog => "No file dialog on this system: install zenity or kdialog",
            PickError::Failed(text) => text,
        })
    }
}

impl std::error::Error for PickError {}

/// What the routes ask of the desktop, so a test can stand in for it.
pub trait Desktop: Send + Sync {
    /// The folder, or the files, the user chose. Empty is a dismissal.
    fn pick<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        files: bool,
    ) -> Boxed<'a, Result<Vec<String>, PickError>>;
    /// Runs "reveal", "copy" or "open" on a path.
    fn run<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        action: &'a str,
        path: &'a str,
        folder: bool,
    ) -> Boxed<'a, Result<(), String>>;
}

/// The desktop of this machine.
pub struct System;

const MAC: bool = cfg!(target_os = "macos");

/// Asks for any number of files and prints one path a line, which a path with
/// a space in it survives.
const CHOOSE_FILES: &str = "set picked to choose file with prompt \"Choose files to attach\" with multiple selections allowed
set out to \"\"
repeat with item_ in picked
\tset out to out & POSIX path of item_ & linefeed
end repeat
return out";

fn installed(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// Whether a dialog failed for want of a desktop session.
pub fn no_session(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    [
        "cannot open display",
        "no display",
        "not allowed to send apple events",
        "application isn't running",
        "no protocol specified",
        "gtk initialization failed",
    ]
    .iter()
    .any(|marker| s.contains(marker))
}

fn command(name: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(name);
    cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
    gostd::process::inherited_limits(cmd.as_std_mut());
    cmd
}

/// What a dialog printed. A non-zero exit is how a dismissal is reported.
async fn dialog(
    cancel: &CancellationToken,
    name: &str,
    args: &[&str],
) -> Result<String, PickError> {
    let mut cmd = command(name, args);
    let out = tokio::select! {
        out = cmd.output() => out,
        () = cancel.cancelled() => return Ok(String::new()),
    };
    match out {
        Ok(out) if out.status.success() => Ok(gostd::lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_owned()),
        Ok(out) if no_session(&gostd::lossy(&out.stderr)) => Err(PickError::Failed(
            "The dialog cannot open: this process has no desktop session".to_owned(),
        )),
        Ok(_) => Ok(String::new()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(PickError::NoDialog),
        Err(e) => Err(PickError::Failed(format!("Open the dialog: {e}"))),
    }
}

async fn launch(cancel: &CancellationToken, mut cmd: Command, name: &str) -> Result<(), String> {
    let status = tokio::select! {
        status = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status() => status,
        () = cancel.cancelled() => return Ok(()),
    };
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("The desktop did not answer: {status}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "The desktop program for this is not installed: {name}"
        )),
        Err(e) => Err(format!("The desktop did not answer: {e}")),
    }
}

impl Desktop for System {
    fn pick<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        files: bool,
    ) -> Boxed<'a, Result<Vec<String>, PickError>> {
        Box::pin(async move {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
            let raw = match (MAC, files) {
                (true, false) => {
                    let script = "POSIX path of (choose folder with prompt \"Choose a project\")";
                    dialog(cancel, "osascript", &["-e", script]).await?
                }
                (true, true) => dialog(cancel, "osascript", &["-e", CHOOSE_FILES]).await?,
                _ if installed("zenity") => {
                    let args: &[&str] = if files {
                        &["--file-selection", "--multiple", "--separator=\n"]
                    } else {
                        &["--file-selection", "--directory"]
                    };
                    dialog(cancel, "zenity", args).await?
                }
                _ if installed("kdialog") => {
                    // kdialog separates files with spaces, which a path can
                    // hold, so it is asked for one.
                    let kind = if files {
                        "--getopenfilename"
                    } else {
                        "--getexistingdirectory"
                    };
                    dialog(cancel, "kdialog", &[kind, &home]).await?
                }
                _ => return Err(PickError::NoDialog),
            };
            let clean = |p: &str| gostd::path::clean(p);
            Ok(if files {
                raw.split('\n')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(clean)
                    .collect()
            } else if raw.is_empty() {
                Vec::new()
            } else {
                vec![clean(&raw)]
            })
        })
    }

    fn run<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        action: &'a str,
        path: &'a str,
        folder: bool,
    ) -> Boxed<'a, Result<(), String>> {
        Box::pin(async move {
            let parent = Path::new(path)
                .parent()
                .map_or_else(|| "/".to_owned(), |p| p.to_string_lossy().into_owned());
            let (name, args): (&str, Vec<&str>) = match (MAC, action) {
                (true, "reveal") => ("open", vec!["-R", path]),
                // The path travels as an argument, so nothing is quoted.
                (true, "copy") => (
                    "osascript",
                    vec![
                        "-e",
                        "on run argv",
                        "-e",
                        "set the clipboard to (POSIX file (item 1 of argv))",
                        "-e",
                        "end run",
                        path,
                    ],
                ),
                (true, _) => ("open", vec![path]),
                (false, "copy") => {
                    return Err("Copying a file is only supported on macOS".to_owned());
                }
                // There is no common way to select a file, so its folder opens.
                (false, "reveal") => ("xdg-open", vec![if folder { path } else { &parent }]),
                (false, _) => ("xdg-open", vec![path]),
            };
            launch(cancel, command(name, &args), name).await
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_without_a_desktop_is_named() {
        for stderr in [
            "Gtk-WARNING: cannot open display: :0",
            "execution error: Not allowed to send Apple events to System Events. (-1743)",
            "No protocol specified",
        ] {
            assert!(super::no_session(stderr), "{stderr}");
        }
        assert!(!super::no_session("user cancelled"));
    }
}
