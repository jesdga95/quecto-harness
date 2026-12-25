//! The harness HTTP API and its two event streams, as the server writes them.
//! Reading is lenient: unknown fields are ignored and a field of the wrong shape
//! reads as absent. Nothing here depends on the key order of a JSON map.

#[macro_use]
mod de;
mod event;
mod git;
mod session;
mod settings;
mod time;

pub use de::{Lenient, Map, Maybe};
pub use event::*;
pub use git::*;
pub use session::*;
pub use settings::*;
pub use time::Timestamp;
