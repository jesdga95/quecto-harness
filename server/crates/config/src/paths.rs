use crate::{Error, fail};
use gostd::path;
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;

/// The locations under the state directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub home: String,
    pub config: String,
    pub allowlist: String,
    pub mcp: String,
    pub memory: String,
    pub routines: String,
    pub sessions: String,
    pub files: String,
    pub uploads: String,
    pub log: String,
    pub token: String,
    pub url: String,
}

impl Paths {
    /// The directory $QUECTO_HARNESS_HOME names, or the one in the user's home.
    pub fn discover() -> Result<Paths, Error> {
        // Read any other way, a path that is not UTF-8 would name another one.
        let var = |name: &str| match std::env::var_os(name).map(|v| v.into_string()) {
            Some(Err(bad)) => fail(format!(
                "${name} {} is not valid UTF-8: name a directory whose path is",
                bad.display()
            )),
            Some(Ok(v)) if !v.is_empty() => Ok(Some(v)),
            _ => Ok(None),
        };
        if let Some(home) = var("QUECTO_HARNESS_HOME")? {
            return match path::abs(&home) {
                Ok(abs) => Ok(Paths::at(&abs)),
                Err(_) => fail(format!(
                    "Resolve $QUECTO_HARNESS_HOME {home}: give it an absolute path"
                )),
            };
        }
        match var("HOME")? {
            Some(home) => Ok(Paths::at(&path::join(&[&home, ".quecto-harness"]))),
            None => fail(
                "Find your home directory: set $QUECTO_HARNESS_HOME to the state directory you want",
            ),
        }
    }

    pub fn at(home: &str) -> Paths {
        let under = |name: &str| path::join(&[home, name]);
        Paths {
            home: home.to_owned(),
            config: under("config.json"),
            allowlist: under("allowlist.json"),
            mcp: under("mcp.json"),
            memory: under("memory.md"),
            routines: under("routines.json"),
            sessions: under("sessions"),
            files: under("files"),
            uploads: under("uploads"),
            log: under("log"),
            token: under("token"),
            url: under("url"),
        }
    }

    /// Creates the state directories, readable by the user alone. One that is
    /// already there is left as it is.
    pub fn ensure_dirs(&self) -> Result<(), Error> {
        for dir in [
            &self.home,
            &self.sessions,
            &self.files,
            &self.uploads,
            &self.log,
        ] {
            if DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .is_err()
            {
                return fail(format!("Create {dir}: check the permissions on its parent"));
            }
        }
        Ok(())
    }
}
