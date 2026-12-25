//! The session's messages: a virtual list that follows a streaming reply, turn
//! folds, the footer of a turn and the popover over a selection.

mod document;
mod footer;
mod list;
mod quote;
mod quote_text;
mod rows;
mod tiles;
mod time;
mod user;
mod view;
mod wait;

pub use view::TranscriptView;
