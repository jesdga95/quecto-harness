//! What the tests and the parity examples share. A server process and a
//! scripted model need no feature, so a crate without a window can use them.

pub mod model;
pub mod server;
mod wire;

#[cfg(feature = "headless")]
pub mod headless;
#[cfg(feature = "screen")]
pub mod screen;
