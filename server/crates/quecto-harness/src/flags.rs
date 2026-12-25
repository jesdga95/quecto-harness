//! The flags, read as Go's flag package reads them: one dash or two, a value
//! after "=" or as the next argument, and reading ends at the first argument
//! that is no flag.

use crate::{Exit, warn};
use std::ffi::OsString;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub listen: String,
    pub no_open: bool,
    pub home: String,
}

const USAGE: &str = "quecto-harness: A local coding agent that talks to a model server you host.

Usage:
  quecto-harness [flags]                  Serve
  quecto-harness open                     Open the desktop app
  quecto-harness service install [flags]  Write and load the OS unit
  quecto-harness service uninstall        Unload and remove the OS unit
  quecto-harness service status           Report unit presence, run state, URL
  quecto-harness version                  Print version, commit, build date

Flags:
  -home string
    \tState directory, default ~/.quecto-harness
  -listen string
    \tLoopback host:port to bind, overriding config.json for this process
  -no-open
    \tDo not open the app after binding";

fn refuse(message: String) -> Exit {
    warn(&message);
    warn(USAGE);
    Exit::Failed(message)
}

fn boolean(text: &str) -> Option<bool> {
    match text {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// None when help was asked for and printed.
pub fn parse(args: &[String]) -> Result<Option<Flags>, Exit> {
    let mut out = Flags::default();
    let mut home_given = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(name) = arg.strip_prefix('-').filter(|n| !n.is_empty()) else {
            break;
        };
        if name == "-" {
            break;
        }
        let name = name.strip_prefix('-').unwrap_or(name);
        if name.starts_with(['-', '=']) {
            return Err(refuse(format!("bad flag syntax: {arg}")));
        }
        let (name, value) = match name.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (name, None),
        };
        let slot = match name {
            "listen" => &mut out.listen,
            "home" => &mut out.home,
            "no-open" => {
                let text = value.unwrap_or("true");
                out.no_open = boolean(text).ok_or_else(|| {
                    refuse(format!(
                        "invalid boolean value {} for -no-open: parse error",
                        gostd::quote(text)
                    ))
                })?;
                continue;
            }
            "h" | "help" => {
                warn(USAGE);
                return Ok(None);
            }
            _ => return Err(refuse(format!("flag provided but not defined: -{name}"))),
        };
        home_given |= name == "home";
        *slot = match value {
            Some(v) => v.to_owned(),
            None => args
                .next()
                .ok_or_else(|| refuse(format!("flag needs an argument: -{name}")))?
                .clone(),
        };
    }
    if !home_given {
        out.home = env_home(std::env::var_os("QUECTO_HARNESS_HOME"))?;
    }
    Ok(Some(out))
}

/// The directory the environment names. One that is not UTF-8 is refused:
/// read any other way it would name another folder.
pub fn env_home(value: Option<OsString>) -> Result<String, Exit> {
    value.unwrap_or_default().into_string().map_err(|bad| {
        Exit::Failed(format!(
            "$QUECTO_HARNESS_HOME {} is not valid UTF-8: name a directory whose path is",
            bad.display()
        ))
    })
}
