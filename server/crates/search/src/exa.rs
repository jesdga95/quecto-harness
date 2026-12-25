use crate::{Error, Hit, MODE_EXCERPTS, MODE_FULL, NAME_EXA, Provider, Query, Results, Searching};
use gohttp::{Cause, Request};
use tokio_util::sync::CancellationToken;

/// The most characters one page is asked for.
const MAX_PAGE_CHARS: i64 = 10000;
/// The most one search may hand back, so a misconfigured endpoint cannot
/// exhaust memory.
const MAX_RESPONSE: usize = 8 << 20;

gostd::go_struct! {
    pub struct ApiRequest {
        pub query: String => "query",
        pub num_results: i64 => "numResults" omitempty,
        pub kind: String => "type" omitempty,
        pub start_published_date: String => "startPublishedDate" omitempty,
        pub contents: ApiContents => "contents",
    }
    /// An absent key asks for nothing, and an empty object asks for that kind
    /// of content with no limit. The two are charged differently.
    pub struct ApiContents {
        pub text: Option<ApiBounded> => "text" omitempty,
        pub highlights: Option<ApiBounded> => "highlights" omitempty,
    }
    pub struct ApiBounded {
        pub max_characters: i64 => "maxCharacters" omitempty,
    }
    pub struct ApiResponse {
        pub results: Vec<ApiHit> => "results",
    }
    pub struct ApiHit {
        pub title: String => "title",
        pub url: String => "url",
        pub text: String => "text",
        pub highlights: Vec<String> => "highlights",
        pub published_date: String => "publishedDate",
    }
    /// Why the endpoint would not answer. The tag names the condition.
    pub struct ApiError {
        pub error: String => "error",
        pub tag: String => "tag",
    }
}

/// The provider at api.exa.ai.
pub struct Exa {
    pub(crate) base_url: String,
    key: String,
    http: gohttp::Client,
}

impl Exa {
    pub fn new(base_url: &str, key: &str, http: gohttp::Client) -> Self {
        Exa {
            base_url: base_url.to_owned(),
            key: key.to_owned(),
            http,
        }
    }

    async fn post(
        &self,
        cancel: &CancellationToken,
        body: &ApiRequest,
    ) -> Result<ApiResponse, Error> {
        let failed = |context: &str, e: &gohttp::Error| Error {
            message: format!("{context}: {e}"),
            canceled: e.cause == Cause::Canceled,
        };
        let body = gojson::to_vec(body).map_err(|e| format!("encode search request: {e}"))?;
        let url = format!(
            "{}/search",
            self.base_url.strip_suffix('/').unwrap_or(&self.base_url)
        );
        let req = Request::post(&url, body)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.key));
        let sent = self.http.send(cancel, &req).await;
        let mut resp = sent.map_err(|e| failed(&format!("search {url}"), &e))?;

        // A refusal explains itself in the body, so that is read first.
        let (raw, stopped) = resp.body.read(cancel, MAX_RESPONSE).await;
        if let Some(e) = stopped {
            return Err(failed("read search response", &e));
        }
        let status = &resp.status_line;
        match resp.status {
            200 => {}
            // A request that is not authenticated is quoted a price, and a key
            // the endpoint rejects is a 401 instead.
            402 => {
                return Err(format!(
                    "search returned {status}, which is also what arrives when no api key \
                     reaches the endpoint: check that a key is saved in the search settings and that \
                     nothing between here and the endpoint strips the header, then the account's credit ({})",
                    reason(&raw)
                )
                .into());
            }
            _ => return Err(format!("search returned {status}: {}", reason(&raw)).into()),
        }
        gostd::from_slice(&raw)
            .map_err(|e| format!("search response was not the expected shape: {e}").into())
    }
}

impl Provider for Exa {
    fn name(&self) -> &'static str {
        NAME_EXA
    }

    fn search<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        query: &'a Query,
    ) -> Searching<'a, Results> {
        Box::pin(async move {
            if query.text.trim().is_empty() {
                return Err("query is required".to_owned().into());
            }
            // Only one kind of content is asked for, since both are charged.
            let share = Some(ApiBounded {
                max_characters: per_page(query.chars, query.hits),
            });
            let (mode, contents) = if query.full {
                (
                    MODE_FULL,
                    ApiContents {
                        text: share,
                        highlights: None,
                    },
                )
            } else {
                (
                    MODE_EXCERPTS,
                    ApiContents {
                        text: None,
                        highlights: share,
                    },
                )
            };
            let request = ApiRequest {
                query: query.text.clone(),
                num_results: query.hits,
                kind: "auto".to_owned(),
                start_published_date: query.since.clone(),
                contents,
            };
            let mut out = Results {
                mode: mode.to_owned(),
                chars: query.chars,
                ..Results::default()
            };
            for hit in self.post(cancel, &request).await?.results {
                // A hit with no address cannot be cited or fetched.
                if hit.url.trim().is_empty() {
                    out.dropped += 1;
                    continue;
                }
                let title = match hit.title.trim() {
                    "" => &hit.url,
                    title => title,
                };
                out.hits.push(Hit {
                    title: title.to_owned(),
                    body: page_body(&hit),
                    published: hit.published_date.trim().to_owned(),
                    url: hit.url,
                });
            }
            Ok(out)
        })
    }

    fn check<'a>(&'a self, cancel: &'a CancellationToken) -> Searching<'a, ()> {
        Box::pin(async move {
            if self.key.is_empty() {
                return Err(
                    "no api key was entered, so the endpoint would only answer with a price"
                        .to_owned()
                        .into(),
                );
            }
            let ping = ApiRequest {
                query: "ping".to_owned(),
                num_results: 1,
                kind: "auto".to_owned(),
                ..ApiRequest::default()
            };
            self.post(cancel, &ping).await.map(|_| ())
        })
    }
}

/// Excerpts joined the way the endpoint joins fragments inside one of them, or
/// the head of the page when there are none.
fn page_body(hit: &ApiHit) -> String {
    let spans = hit
        .highlights
        .iter()
        .map(|h| h.trim())
        .filter(|h| !h.is_empty());
    let spans: Vec<&str> = spans.collect();
    if spans.is_empty() {
        return hit.text.trim().to_owned();
    }
    spans.join("\n...\n")
}

/// Divides a search's budget across the pages it asked for. Zero is no limit,
/// so a share is at least one.
pub(crate) fn per_page(chars: i64, hits: i64) -> i64 {
    if chars <= 0 {
        return 0;
    }
    (chars / hits.max(1)).clamp(1, MAX_PAGE_CHARS)
}

/// The endpoint's own explanation of a refusal, or the start of the body.
fn reason(body: &[u8]) -> String {
    match gostd::from_slice::<ApiError>(body) {
        Ok(e) if !e.error.is_empty() && !e.tag.is_empty() => format!("{} ({})", e.error, e.tag),
        Ok(e) if !e.error.is_empty() => e.error,
        _ => snippet(body),
    }
}

fn snippet(body: &[u8]) -> String {
    let body = gostd::trim_bytes(body);
    match body.len() {
        0 => "no body".to_owned(),
        201.. => format!("{}...", gostd::lossy(&body[..200])),
        _ => gostd::lossy(body).into_owned(),
    }
}
