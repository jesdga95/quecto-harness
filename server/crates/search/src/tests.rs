use crate::exa::{ApiRequest, Exa, per_page};
use crate::{
    MODE_EXCERPTS, MODE_FULL, NAME_EXA, NAMES, Provider, Providers, Query, Results, default_url,
    valid_name,
};
use gohttp::testing::{Reply, Seen, Server};
use tokio_util::sync::CancellationToken;

/// The endpoint's own answer, as it was captured.
fn fixture(name: &str) -> String {
    let path = format!(
        "{}/testdata/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

async fn endpoint(status: u16, body: impl Into<String>) -> Server {
    let body = body.into();
    Server::start(move |_| {
        let mut reply = Reply::new(status, body.clone());
        let reason = match status {
            200 => "OK",
            401 => "Unauthorized",
            402 => "Payment Required",
            _ => "Bad Gateway",
        };
        reply.status = format!("{status} {reason}");
        reply
    })
    .await
}

fn provider(server: &Server) -> Exa {
    Exa::new(&server.url, "k", gohttp::Client::default())
}

fn query(text: &str, hits: i64, chars: i64) -> Query {
    Query {
        text: text.to_owned(),
        hits,
        chars,
        ..Query::default()
    }
}

fn sent(seen: &Seen) -> ApiRequest {
    gostd::from_slice(&seen.body).unwrap()
}

async fn search(server: &Server, query: &Query) -> Result<Results, String> {
    let found = provider(server)
        .search(&CancellationToken::new(), query)
        .await;
    found.map_err(|e| e.message)
}

#[tokio::test]
async fn a_captured_search_is_decoded() {
    let server = endpoint(200, fixture("exa-search.json")).await;
    let found = search(&server, &query("go error handling", 3, 1200))
        .await
        .unwrap();
    let seen = server.last();
    assert_eq!(
        (seen.path(), seen.header("authorization")),
        ("/search", "Bearer k")
    );
    let asked = sent(&seen);
    assert_eq!((asked.num_results, asked.kind.as_str()), (3, "auto"));
    // Excerpts and text are charged separately, so only one is asked for.
    assert_eq!(asked.contents.highlights.unwrap().max_characters, 400);
    assert!(asked.contents.text.is_none());
    assert_eq!((found.mode.as_str(), found.hits.len()), (MODE_EXCERPTS, 3));
    assert_eq!(found.hits[0].title, "Error handling and Go");
    assert_eq!(found.hits[0].published, "2011-07-12T00:00:00.000Z");
    assert_eq!(found.hits[1].published, "");
    assert!(
        found.hits[0].body.contains("\n...\n") && found.hits[0].body.contains("abnormal state")
    );
}

#[tokio::test]
async fn full_pages_are_asked_for_as_text() {
    let server = endpoint(200, fixture("exa-full.json")).await;
    let full = Query {
        full: true,
        ..query("go error handling", 1, 2000)
    };
    let found = search(&server, &full).await.unwrap();
    let asked = sent(&server.last());
    assert_eq!(asked.contents.text.unwrap().max_characters, 2000);
    assert!(asked.contents.highlights.is_none());
    assert!(!server.last().text().to_lowercase().contains("sections"));
    assert_eq!((found.mode.as_str(), found.hits.len()), (MODE_FULL, 1));
    assert!(
        found.hits[0]
            .body
            .contains("essential feature of solid code")
    );
}

#[tokio::test]
async fn an_unset_cap_is_left_out() {
    let server = endpoint(200, fixture("exa-search.json")).await;
    search(&server, &query("q", 1, 0)).await.unwrap();
    assert_eq!(
        server.last().text(),
        r#"{"query":"q","numResults":1,"type":"auto","contents":{"highlights":{}}}"#
    );
}

#[tokio::test]
async fn a_share_is_held_to_the_ceiling() {
    let server = endpoint(200, fixture("exa-search.json")).await;
    search(&server, &query("q", 1, 100_000)).await.unwrap();
    assert_eq!(
        sent(&server.last())
            .contents
            .highlights
            .unwrap()
            .max_characters,
        10_000
    );
    assert_eq!(
        (per_page(100_000, 1), per_page(0, 10), per_page(5, 10)),
        (10_000, 0, 1)
    );
}

#[tokio::test]
async fn the_date_is_passed_through() {
    let server = endpoint(200, fixture("exa-search.json")).await;
    let since = Query {
        since: "2024-06-01".to_owned(),
        ..query("q", 1, 0)
    };
    search(&server, &since).await.unwrap();
    assert_eq!(sent(&server.last()).start_published_date, "2024-06-01");
}

#[tokio::test]
async fn thin_hits_are_kept_and_those_without_an_address_dropped() {
    let body = r#"{"results":[{"url":"https://example.org/thin"},{"title":"No address","text":"orphaned"},{"url":"   ","title":"Blank address"}]}"#;
    let found = search(&endpoint(200, body).await, &query("q", 3, 500))
        .await
        .unwrap();
    assert_eq!((found.hits.len(), found.dropped), (1, 2));
    assert_eq!(found.hits[0].title, "https://example.org/thin");
}

#[tokio::test]
async fn separate_excerpts_are_joined() {
    let body = r#"{"results":[{"url":"https://example.org/a","highlights":["first span","  ","second span"]}]}"#;
    let found = search(&endpoint(200, body).await, &query("q", 1, 0))
        .await
        .unwrap();
    assert_eq!(found.hits[0].body, "first span\n...\nsecond span");
}

#[tokio::test]
async fn a_402_names_both_causes() {
    let server = endpoint(402, fixture("exa-402.json")).await;
    let e = search(&server, &query("q", 1, 0)).await.unwrap_err();
    for want in [
        "402 Payment Required",
        "no api key reaches the endpoint",
        "check that a key is saved in the search settings",
        "Payment required to access this resource",
    ] {
        assert!(e.contains(want), "{e}");
    }
    for spilled in ["accepts", "payTo", "0x"] {
        assert!(!e.contains(spilled), "{e}");
    }
}

#[tokio::test]
async fn a_401_carries_the_sentence_of_the_endpoint() {
    let server = endpoint(401, fixture("exa-401.json")).await;
    let e = search(&server, &query("q", 1, 0)).await.unwrap_err();
    assert!(
        e.contains("401 Unauthorized") && e.contains("Invalid API key (INVALID_API_KEY)"),
        "{e}"
    );
}

#[tokio::test]
async fn an_answer_that_is_not_json_is_an_error() {
    let server = endpoint(200, "<html><body>edge</body></html>").await;
    let e = search(&server, &query("q", 1, 0)).await.unwrap_err();
    assert!(e.contains("not the expected shape"), "{e}");
}

#[tokio::test]
async fn a_refusal_without_a_reason_quotes_the_body() {
    let e = search(&endpoint(502, "x".repeat(500)).await, &query("q", 1, 0))
        .await
        .unwrap_err();
    assert_eq!(
        e,
        format!("search returned 502 Bad Gateway: {}...", "x".repeat(200))
    );
    // The cut falls inside a character.
    let e = search(
        &endpoint(502, format!("{}é tail", "x".repeat(199))).await,
        &query("q", 1, 0),
    )
    .await
    .unwrap_err();
    assert!(e.ends_with("x\u{FFFD}..."), "{e}");
}

#[tokio::test]
async fn a_check_sends_the_cheapest_request() {
    let server = endpoint(200, fixture("exa-check.json")).await;
    provider(&server)
        .check(&CancellationToken::new())
        .await
        .unwrap();
    let [seen] = server.seen().try_into().unwrap();
    assert_eq!(
        seen.text(),
        r#"{"query":"ping","numResults":1,"type":"auto","contents":{}}"#
    );
    assert_eq!(seen.header("authorization"), "Bearer k");
}

#[tokio::test]
async fn nothing_is_sent_without_a_key_or_a_query() {
    let server = endpoint(200, fixture("exa-check.json")).await;
    let keyless = Exa::new(&server.url, "", gohttp::Client::default());
    let e = keyless.check(&CancellationToken::new()).await.unwrap_err();
    assert!(e.message.contains("no api key was entered"));
    assert_eq!(
        search(&server, &query("   ", 1, 0)).await.unwrap_err(),
        "query is required"
    );
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn an_empty_address_takes_the_default() {
    let built = Exa::new(default_url(NAME_EXA), "k", gohttp::Client::default());
    assert_eq!(built.base_url, "https://api.exa.ai");
    assert_eq!(
        Providers::new().get(NAME_EXA, "", "k").unwrap().name(),
        NAME_EXA
    );
    // An unused token cancels before anything is sent to that address.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let provider = Providers::new().get(NAME_EXA, "", "k").unwrap();
    let e = provider.check(&cancel).await.unwrap_err();
    assert!(e.canceled);
    assert_eq!(
        e.message,
        "search https://api.exa.ai/search: Post \"https://api.exa.ai/search\": context canceled"
    );
}

/// Each request the Go server was recorded sending to the search endpoint,
/// read and written again.
#[test]
fn recorded_requests_render_the_same() {
    let folder = format!(
        "{}/../../../conformance/golden/darwin",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut count = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let text = std::fs::read(file.unwrap().path()).unwrap();
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut lines = text.split('\n');
        while let Some(line) = lines.next() {
            if line.starts_with("POST /search ") {
                let body = lines.next().unwrap();
                let read: ApiRequest = gostd::from_str(body).unwrap();
                assert_eq!(gojson::to_string(&read).unwrap(), body);
                assert!(
                    line.starts_with("POST /search [Authorization: Bearer ")
                        && line.ends_with("; Content-Type: application/json]")
                );
                count += 1;
            }
        }
    }
    assert_eq!(count, 11);
}

#[test]
fn names_list_every_provider() {
    assert_eq!(NAMES.first(), Some(&NAME_EXA));
    assert!(valid_name("exa") && !valid_name("nope") && !valid_name(""));
}

#[test]
fn default_url_names_the_endpoint() {
    assert_eq!(default_url(NAME_EXA), "https://api.exa.ai");
    assert_eq!(default_url("nope"), "");
}

#[tokio::test]
async fn builds_the_named_provider() {
    let built = Providers::new()
        .get(NAME_EXA, "https://example.org", "k")
        .unwrap();
    assert_eq!(built.name(), "exa");
}

#[tokio::test]
async fn refuses_a_name_it_does_not_know() {
    let e = Providers::new()
        .get("nope", "https://example.org", "k")
        .err()
        .unwrap();
    assert_eq!(e.message, "no provider named nope");
}
