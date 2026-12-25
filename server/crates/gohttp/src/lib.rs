//! An HTTP client with the behaviour of Go's net/http: the same headers, proxy
//! variables, redirects and connection reuse, and errors worded the same way.
//! It speaks HTTP/1.1 only, asks for no compression and never repeats a
//! request that reached a server.

mod client;
mod dial;
mod error;
mod proxy;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use client::{Body, Client, Options, Request, Response};
pub use error::{Cause, Error};

#[cfg(test)]
mod tests;
