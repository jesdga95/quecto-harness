//! The harness server: a local coding agent that talks to a model server you
//! host. The desktop app is its page.

mod flags;
mod serve;

use config::Paths;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Why the program ends, and the status it ends with.
enum Exit {
    Failed(String),
    Status(u8),
}

impl From<String> for Exit {
    fn from(message: String) -> Self {
        Exit::Failed(message)
    }
}

impl From<config::Error> for Exit {
    fn from(e: config::Error) -> Self {
        Exit::Failed(e.to_string())
    }
}

/// Writes a line to stdout. A reader that has gone is not an error.
fn say(line: &str) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

fn warn(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// Unblocks every signal and drops inherited ignores. Both come from the program
/// that started this one, pass on to every command, and would hide the end of a
/// child or a request to stop. An ignored hangup stays, which `nohup` asks for.
fn reset_signals() {
    // SAFETY: the set is initialised before it is read, and no other thread runs.
    unsafe {
        let mut none = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        for signal in [
            libc::SIGQUIT,
            libc::SIGTERM,
            libc::SIGALRM,
            libc::SIGUSR1,
            libc::SIGUSR2,
            libc::SIGCHLD,
        ] {
            libc::signal(signal, libc::SIG_DFL);
        }
    }
}

fn main() -> std::process::ExitCode {
    reset_signals();
    gostd::process::raise_file_limit();
    match arguments(std::env::args_os().skip(1)).and_then(|args| run(&args)) {
        Ok(()) => 0.into(),
        Err(Exit::Status(code)) => code.into(),
        Err(Exit::Failed(message)) => {
            warn(&format!("Quecto-harness: {message}"));
            1.into()
        }
    }
}

/// The arguments as text, which everything they name is kept as.
fn arguments(given: impl Iterator<Item = OsString>) -> Result<Vec<String>, Exit> {
    given
        .map(|arg| {
            arg.into_string().map_err(|bad| {
                Exit::Failed(format!("Argument {} is not valid UTF-8", bad.display()))
            })
        })
        .collect()
}

fn run(args: &[String]) -> Result<(), Exit> {
    match args.split_first() {
        Some((command, rest)) if !command.starts_with('-') => match command.as_str() {
            "version" => {
                say(&format!(
                    "quecto-harness {VERSION} ({}, built {}, rust)",
                    option_env!("QUECTO_COMMIT").unwrap_or("none"),
                    option_env!("QUECTO_DATE").unwrap_or("unknown"),
                ));
                Ok(())
            }
            // Accepted by name, since the usage lists serving as the default.
            "serve" => serve::serve(rest),
            "open" => open(rest),
            "service" => service(rest),
            other => Err(Exit::Failed(format!(
                "No command {}: try serve, open, service or version",
                gostd::quote(other)
            ))),
        },
        _ => serve::serve(args),
    }
}

fn paths(home: &str) -> Result<Paths, Exit> {
    if home.is_empty() {
        return Ok(Paths::discover()?);
    }
    let abs = gostd::path::abs(home)
        .map_err(|_| format!("Resolve --home {home}: give it an absolute path"))?;
    Ok(Paths::at(&abs))
}

/// The bundle this program is inside, if it is inside one.
fn bundle(exe: &Path) -> Option<&Path> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
}

/// Starts the desktop app over the same state directory. It is not waited for.
fn open_app(home: &str) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("The desktop app runs on macOS only".to_owned());
    }
    let mut command = Command::new("open");
    command
        .arg("--env")
        .arg(format!("QUECTO_HARNESS_HOME={home}"));
    let exe = std::env::current_exe().unwrap_or_default();
    match bundle(&exe) {
        Some(app) => command.arg(app),
        None => command.args(["-a", "Quecto Harness"]),
    };
    gostd::process::inherited_limits(&mut command);
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if status.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(
            "Open the app: Quecto Harness was not found: install it, then run quecto-harness open"
                .to_owned(),
        )
    }
}

fn open(args: &[String]) -> Result<(), Exit> {
    let Some(flags) = flags::parse(args)? else {
        return Ok(());
    };
    let p = paths(&flags.home)?;
    // The app attaches to the server the url file names.
    if std::fs::metadata(&p.url).is_err() {
        return Err(Exit::Failed(format!(
            "No saved URL at {}: start quecto-harness first, or check service status",
            p.url
        )));
    }
    Ok(open_app(&p.home)?)
}

fn service(args: &[String]) -> Result<(), Exit> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(Exit::Failed(
            "Service needs a subcommand: install, uninstall or status".to_owned(),
        ));
    };
    let Some(flags) = flags::parse(rest)? else {
        return Ok(());
    };
    let p = paths(&flags.home)?;
    match sub.as_str() {
        "install" => {
            if !flags.listen.is_empty() {
                serve::refuse_remote(&flags.listen)?;
            }
            p.ensure_dirs()?;
            let spec = service::Spec::new(&p.home, &flags.listen)?;
            service::install(&spec)?;
            if cfg!(target_os = "linux") {
                say(
                    "If you want this running without a login session: loginctl enable-linger $USER",
                );
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(url) = std::fs::read_to_string(&p.url) {
                    say(&format!("Installed and running, open {}", url.trim()));
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            say(&format!(
                "Installed, but no URL appeared: check {}/harness.err",
                p.log
            ));
            Ok(())
        }
        "uninstall" => {
            service::uninstall(&p.home)?;
            say(&format!(
                "Removed the unit. Config, token and sessions are still in {}",
                p.home
            ));
            Ok(())
        }
        "status" => {
            let st = service::report(&p.home)?;
            say(&format!("Unit      {}", st.unit));
            let state = if st.running && !st.detail.is_empty() {
                format!("Running ({})", st.detail)
            } else if st.running {
                "Running".to_owned()
            } else if st.installed {
                "Installed, not running".to_owned()
            } else {
                "Not installed".to_owned()
            };
            say(&format!("State     {state}"));
            say(&format!("URL       {}", st.url));
            say(&format!("Token     {} (delete to rotate)", p.token));
            say(&format!("Logs      {}/harness.log", p.log));
            match (st.running, st.installed) {
                (true, _) => Ok(()),
                (false, true) => Err(Exit::Status(3)),
                (false, false) => Err(Exit::Status(4)),
            }
        }
        other => Err(Exit::Failed(format!(
            "No service subcommand {}: try install, uninstall or status",
            gostd::quote(other)
        ))),
    }
}

#[cfg(test)]
mod tests;
