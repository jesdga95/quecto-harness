//! The panel's context, agents and processes sections.
//!
//! Each view reads the `state::Store` global, draws its whole section with the
//! path row, and fills the box it is given.

mod chrome;
mod context;
mod measure;
mod processes;
mod runs;

#[cfg(test)]
mod behaviour;

pub use context::ContextPanel;
pub use processes::ProcessesPanel;
pub use runs::RunsPanel;
