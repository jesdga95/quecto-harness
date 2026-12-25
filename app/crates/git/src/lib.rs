//! The panel's git section: the working tree with its file and hunk actions,
//! the commit box, branches and history.
//!
//! [`GitView`] reads the `state::Store` global and waits for no running turn.

mod actions;
mod changes;
mod history;
mod model;
mod toolbar;
mod view;

pub use view::GitView;
