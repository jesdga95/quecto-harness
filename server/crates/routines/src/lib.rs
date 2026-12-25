//! Keeps the prompts that run on a schedule, in one JSON file. Times are read
//! in the routine's time zone, or in the system's for one that names none.

mod schedule;
mod store;

pub use store::{Runner, Store};

use config::Mode;
use gostd::{Time, go_struct};

pub const DAILY: &str = "daily";
pub const WEEKDAYS: &str = "weekdays";
pub const WEEKLY: &str = "weekly";
pub const ONCE: &str = "once";

/// What a routine can fail with. The text is shown to a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NotFound,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotFound => "No routine has that id: it may have been deleted",
            Error::Other(text) => text,
        })
    }
}

impl std::error::Error for Error {}

fn fail<T>(text: impl Into<String>) -> Result<T, Error> {
    Err(Error::Other(text.into()))
}

go_struct! {
    /// One scheduled prompt.
    pub struct Routine {
        pub id: String => "id",
        pub name: String => "name",
        pub project: String => "project",
        pub prompt: String => "prompt",
        pub repeat: String => "repeat",
        /// HH:MM.
        pub time: String => "time",
        /// Read for weekly, 0 being Sunday.
        pub day: i64 => "day",
        /// YYYY-MM-DD, read for once.
        pub date: String => "date" omitempty,
        /// The IANA name of the time zone the time is read in.
        pub zone: String => "zone" omitempty,
        /// The permission mode a run works in.
        pub mode: Mode => "mode",
        pub enabled: bool => "enabled",
        pub catch_up: bool => "catch_up",
        pub next: Time => "next",
        /// Newest first.
        pub runs: Vec<Run> => "runs" omitempty,
    }

    /// One attempt: the conversation it started, or why there is none.
    pub struct Run {
        pub at: Time => "at",
        pub session: String => "session" omitempty,
        pub error: String => "error" omitempty,
    }
}

impl Routine {
    /// Fills the defaults and reports what a person has to fix.
    pub fn check(&mut self) -> Result<(), Error> {
        self.name = gostd::trim(&self.name).to_owned();
        self.prompt = gostd::trim(&self.prompt).to_owned();
        if self.name.is_empty() || self.prompt.is_empty() {
            return fail("A routine needs a name and a prompt");
        }
        if self.mode.as_str().is_empty() {
            self.mode = Mode::Ask;
        }
        if matches!(self.mode, Mode::Other(_)) {
            return fail("Permissions must be ask, allowlist or full");
        }
        if schedule::clock(&self.time).is_none() {
            return fail("Give the time as HH:MM, such as 09:00");
        }
        // A paused routine reads no clock, so one whose zone no longer loads can
        // still be paused.
        if self.enabled {
            self.location()?;
        }
        match self.repeat.as_str() {
            DAILY | WEEKDAYS => Ok(()),
            WEEKLY if (0..7).contains(&self.day) => Ok(()),
            WEEKLY => fail("Choose a day of the week"),
            ONCE if schedule::calendar(&self.date).is_some() => Ok(()),
            ONCE => fail("Give the date as YYYY-MM-DD"),
            _ => fail("Repeat must be daily, weekdays, weekly or once"),
        }
    }
}

#[cfg(test)]
mod tests;
