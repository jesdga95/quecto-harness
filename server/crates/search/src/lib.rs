//! Answers a query with what the pages say about it. The provider is named in
//! configuration and never detected. Each returns the part of a page that
//! answers the query beside the hit, so finding a page and reading it are one
//! call. A hit that arrives without its excerpts is still a hit.

mod exa;

use std::future::Future;
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

pub const NAME_EXA: &str = "exa";

/// Every provider there is.
pub const NAMES: &[&str] = &[NAME_EXA];

/// What a search asks each page for: the parts that answer the query, or the
/// page from the top.
pub const MODE_EXCERPTS: &str = "excerpts";
pub const MODE_FULL: &str = "full";

pub fn valid_name(name: &str) -> bool {
    NAMES.contains(&name)
}

/// The address a provider's account starts at, or empty for an unknown one.
pub fn default_url(name: &str) -> &'static str {
    match name {
        NAME_EXA => "https://api.exa.ai",
        _ => "",
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub hits: i64,
    /// Asks for the page from the top instead of the parts that answer.
    pub full: bool,
    /// What the whole search may carry. Each page is asked for a share of it,
    /// and zero sets no limit.
    pub chars: i64,
    /// How old a page may be, as an ISO date. Empty asks for any age.
    pub since: String,
}

/// One result. The body is excerpts joined, or the head of the page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub body: String,
    pub published: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub mode: String,
    /// The budget the search was asked to keep to.
    pub chars: i64,
    /// How many hits came back with no address.
    pub dropped: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Error {
    pub message: String,
    /// The caller cancelled the search.
    pub canceled: bool,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Error {
            message,
            canceled: false,
        }
    }
}

pub type Searching<'a, T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'a>>;

/// One service that answers a query.
pub trait Provider: Send + Sync {
    fn name(&self) -> &'static str;
    fn search<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        query: &'a Query,
    ) -> Searching<'a, Results>;
    /// The cheapest request the endpoint accepts, for the Test button. It
    /// spends one search like any other.
    fn check<'a>(&'a self, cancel: &'a CancellationToken) -> Searching<'a, ()>;
}

/// Builds the provider a configuration names. The HTTP client is shared, so a
/// run of searches keeps one connection. The caller sets the time limit by
/// cancelling the token.
#[derive(Debug, Clone, Default)]
pub struct Providers {
    http: gohttp::Client,
}

impl Providers {
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty address takes the provider's own.
    pub fn get(
        &self,
        name: &str,
        base_url: &str,
        api_key: &str,
    ) -> Result<Box<dyn Provider>, Error> {
        let base_url = if base_url.is_empty() {
            default_url(name)
        } else {
            base_url
        };
        match name {
            NAME_EXA => Ok(Box::new(exa::Exa::new(
                base_url,
                api_key,
                self.http.clone(),
            ))),
            _ => Err(format!("no provider named {name}").into()),
        }
    }
}

#[cfg(test)]
mod tests;
