//! What the screens read and do: the entities of the app, and the pure logic
//! they draw with.

pub mod app;
pub mod artifacts;
pub mod attachments;
pub mod derived;
mod dialogs;
pub mod dock;
pub mod drafts;
pub mod files;
pub mod format;
pub mod keys;
pub mod notices;
pub mod patch;
pub mod prefs;
pub mod proc;
pub mod question;
pub mod quote;
pub mod search;
pub mod session;
pub mod steps;
mod store;
pub mod turns;

pub use client::{self, plan, tools, transcript};
pub use dialogs::Reply;
pub use store::{GitData, RunsData, SessionChanged, Store};
