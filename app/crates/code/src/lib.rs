//! Code outside markdown: diffs, numbered files, write previews, terminal
//! cards and plain mono blocks.
//! A [`Doc`] holds the lines and is built once; keep it, or ask [`cached`] for
//! it. The blocks draw it. Only the lines inside the window are shaped, and
//! colouring runs off the main thread for anything long.

mod blocks;
mod doc;
mod lang;
mod memory;
mod pane;
mod select;

pub use blocks::{
    DiffBlock, FileBlock, LogView, MonoBlock, SourceView, TerminalCard, WriteDiff, chain_scroll,
};
pub use doc::{Doc, Kind, Row};
pub use lang::language_of_path;
pub use memory::{Memory, cached, clear};
pub use select::{Selectable, scope_of, selectable};
