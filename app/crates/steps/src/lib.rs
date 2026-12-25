//! The rows of an opened turn: a step with its body, the todo list and what a
//! search found. Every row has one shape.
//!
//! A [`StepRow`] is stateless to its owner. What the reader opened is kept by
//! item id and forgotten by [`clear`].

mod row;
mod search;
mod shot;
mod todo;

pub use row::StepRow;
pub use search::SearchResults;
pub use todo::TodoList;

/// Forgets what was opened, for a change of conversation.
pub fn clear(cx: &mut gpui::App) {
    code::clear(cx);
}
