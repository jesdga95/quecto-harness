//! Persists sessions, one JSON file each, with an index for the sidebar, and
//! the attachments beside them. It does not know what a turn is.

mod files;
mod session;
mod sessions;
mod uploads;

pub use files::{Files, new_file_id};
pub use session::*;
pub use sessions::Sessions;
pub use uploads::Uploads;

/// What the store can fail with. The text is shown to a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NotFound,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotFound => "No session with that id",
            Error::Other(text) => text,
        })
    }
}

impl std::error::Error for Error {}

fn fail<T>(text: impl Into<String>) -> Result<T, Error> {
    Err(Error::Other(text.into()))
}

#[cfg(test)]
mod tests;
