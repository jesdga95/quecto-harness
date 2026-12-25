//! The harness client: every endpoint, the two event streams and the pure
//! transcript logic. It has no UI dependency and runs on any executor.

mod api;
pub mod clock;
mod error;
pub mod http;
pub mod js;
pub mod map;
pub mod mock;
pub mod model;
pub mod partial;
pub mod plan;
mod stream;
pub mod tools;
pub mod transcript;
pub mod transport;

pub use api::Client;
pub use error::ApiError;
pub use model::*;
pub use protocol;
pub use stream::{FeedStream, SessionStream};
