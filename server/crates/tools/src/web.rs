//! web_search: the one tool that leaves the machine.

use crate::args::decode;
use crate::{Outcome, Runner, truncate};
use gostd::quote;
use search::{Hit, Query, Results};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write;
use tokio_util::sync::CancellationToken;

/// The least a budget gives one result. Below it a page comes back as a line and
/// a half, so a smaller budget buys fewer results instead.
const MIN_CHARS_PER_HIT: i64 = 250;

args! {
    pub struct WebSearchArgs("tools.WebSearchArgs") {
        pub query: String => "query",
        pub results: i64 => "results",
        pub full: bool => "full",
        pub since: String => "since",
    }
}

impl Runner {
    /// Runs one search and answers with what the pages say.
    pub async fn web_search(
        &self,
        cancel: &CancellationToken,
        raw: &str,
    ) -> Result<Outcome, String> {
        let args: WebSearchArgs = decode("web_search", raw)?;
        let text = args.query.trim();
        if text.is_empty() {
            return Err("query is required".to_owned());
        }
        let Some(provider) = &self.search else {
            return Err(
                "web search is not configured: no provider is named in settings".to_owned(),
            );
        };
        // The endpoint would answer another shape with a refusal that names the
        // wrong thing.
        let since = args.since.trim();
        if !since.is_empty() && !is_date(since) {
            return Err("since is not a date: use the form 2024-06-01".to_owned());
        }

        let mut hits = match args.results {
            n if n <= 0 || n > self.search_hits => self.search_hits,
            n => n,
        };
        if self.search_chars > 0 {
            hits = hits.min(self.search_chars / MIN_CHARS_PER_HIT).max(1);
        }
        // Full pages spend the budget on depth.
        if args.full {
            hits = hits.min(2);
        }
        let query = Query {
            text: text.to_owned(),
            hits,
            chars: self.search_chars,
            full: args.full,
            since: since.to_owned(),
        };

        let limited = cancel.child_token();
        let searching = provider.search(&limited, &query);
        let found = if self.search_timeout.is_zero() {
            searching.await
        } else {
            tokio::pin!(searching);
            tokio::select! {
                found = &mut searching => found,
                () = tokio::time::sleep(self.search_timeout) => {
                    limited.cancel();
                    let mut found = searching.await;
                    if let Err(e) = &mut found
                        && e.canceled
                        && !cancel.is_cancelled()
                    {
                        e.message = e.message.replace("context canceled", "context deadline exceeded");
                    }
                    found
                }
            }
        };
        let found = found.map_err(|e| e.message)?;

        let (output, truncated) = truncate(&render(&args.query, &found), self.output_limit);
        let mut meta: BTreeMap<String, Value> = BTreeMap::new();
        let mut put = |name: &str, value: Value| meta.insert(name.to_owned(), value);
        put("provider", provider.name().into());
        put("query", args.query.clone().into());
        put("mode", found.mode.clone().into());
        put("chars", found.chars.into());
        put("hits", found.hits.iter().map(address).collect());
        // Left out when there is nothing to say, so that no zero reads as a fact.
        if found.dropped > 0 {
            put("dropped", found.dropped.into());
        }
        if !since.is_empty() {
            put("since", since.into());
        }
        Ok(Outcome {
            bytes: output.len(),
            output,
            truncated,
            meta: Some(meta),
            ..Outcome::default()
        })
    }
}

/// Where a result is, without what it said, which the output already holds.
fn address(hit: &Hit) -> Value {
    json!({"title": hit.title, "url": hit.url, "published": hit.published})
}

fn is_date(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

/// What the model reads: one block for each hit, with the address on its own
/// line so that it survives being quoted back.
fn render(query: &str, found: &Results) -> String {
    let query = quote(query);
    let dropped = found.dropped;
    let mut out = match found.hits.len() {
        0 if dropped > 0 => {
            return format!("No usable results for {query}: {dropped} came back with no address.");
        }
        0 => return format!("No results for {query}."),
        1 => format!("1 result for {query}.\n"),
        n => format!("{n} results for {query}.\n"),
    };
    for (i, hit) in found.hits.iter().enumerate() {
        let _ = write!(out, "\n{}. {}\n{}\n", i + 1, hit.title, hit.url);
        if !hit.published.is_empty() {
            let _ = writeln!(out, "published {}", hit.published);
        }
        if !hit.body.is_empty() {
            let _ = write!(out, "\n{}\n", hit.body);
        }
    }
    match dropped {
        0 => {}
        1 => out.push_str("\n1 further result had no address and was dropped.\n"),
        n => {
            let _ = writeln!(
                out,
                "\n{n} further results had no address and were dropped."
            );
        }
    }
    out
}
