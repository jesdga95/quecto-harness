use super::completions;
use super::json::{Object, error_field};
use super::llamacpp::{self, Llama};
use crate::registry::{Spec, sampling};
use crate::{
    Backend, ChatRequest, Error, Features, Future, Info, Model, OnEvent, Props, Ready, Reply,
};
use gohttp::Request;
use tokio_util::sync::CancellationToken;

inventory::submit! {
    Spec {
        name: "basalt",
        label: "Basalt",
        hint: "A Basalt local inference server.",
        sampling: &[
            sampling::TEMPERATURE,
            sampling::TOP_P,
            sampling::TOP_K,
            sampling::REPEAT_PENALTY,
            sampling::SEED,
        ],
        order: 20,
        default: false,
        key_header: None,
        new: |c| Box::new(Basalt(Llama::new(c, read_features))),
    }
}

/// Ends a running reply's thinking so it goes on to its answer.
const ANSWER_NOW_PATH: &str = "/v1/answer_now";

/// Keeps a conversation on the slot holding its cache.
const HEADER_SESSION: &str = "x-session-id";
/// Names a request before any of its reply has arrived.
const HEADER_REQUEST_ID: &str = "x-client-request-id";

/// A Basalt server speaks llama.cpp's protocol. It adds features to the
/// properties, reads the names of the session and the request, and can end a
/// reply's thinking.
struct Basalt(Llama);

gostd::go_struct! {
    pub struct BasaltProps {
        pub basalt: Option<BasaltKey> => "basalt",
    }
    pub struct BasaltKey {
        pub version: Option<String> => "version",
        pub capabilities: Vec<String> => "capabilities",
    }
}

fn read_features(raw: &str) -> serde_json::Result<Features> {
    let body: BasaltProps = gostd::from_str(raw)?;
    let caps = body.basalt.unwrap_or_default().capabilities;
    let has = |name: &str| caps.iter().any(|c| c == name);
    Ok(Features {
        answer_now: has("answer_now"),
        documents: has("documents"),
        video: has("video"),
    })
}

/// Starts the message of a prompt too long for the slot. On chat completions
/// the refusal carries no code.
const OVERFLOW: &str = "request exceeds the context window";

fn is_overflow(body: &[u8]) -> bool {
    llamacpp::is_overflow(body)
        || completions::is_overflow(body)
        || error_field(body, "message").starts_with(OVERFLOW)
}

impl Backend for Basalt {
    fn detect<'a>(&'a self, cancel: &'a CancellationToken) -> Future<'a, Result<Info, Error>> {
        self.0.detect(cancel)
    }

    fn models<'a>(
        &'a self,
        cancel: &'a CancellationToken,
    ) -> Future<'a, Result<Vec<Model>, Error>> {
        self.0.models(cancel)
    }

    fn prepare<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Ready, Error>> {
        self.0.prepare(cancel, model)
    }

    fn props<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Props, Error>> {
        self.0.props(cancel, model)
    }

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(async move {
            let named = [
                (HEADER_SESSION, req.session.as_str()),
                (HEADER_REQUEST_ID, &req.request_id),
            ];
            let headers: Vec<_> = named.into_iter().filter(|(_, v)| !v.is_empty()).collect();
            self.0.send(cancel, req, &headers, on, is_overflow).await
        })
    }

    /// A request that is no longer thinking, or is unknown, has nothing to end.
    fn answer_now<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        request_id: &'a str,
    ) -> Future<'a, Result<bool, Error>> {
        Box::pin(async move {
            const OP: &str = "answer now";
            let c = &self.0.client;
            let body = Object::new().with("request_id", request_id).into_bytes();
            let req = Request::post(format!("{}{ANSWER_NOW_PATH}", c.base_url), body)
                .header("content-type", "application/json")
                .header("accept", "application/json");
            let sent = c.send(cancel, req).await;
            let mut resp = sent.map_err(|e| Error::transport(OP, &c.base_url, &e))?;
            let (raw, _) = resp.body.read(cancel, 8 << 10).await;
            match resp.status {
                200 => Ok(true),
                400 | 404 | 409 => Ok(false),
                status => Err(Error::refused(OP, &c.base_url, "", status, raw)),
            }
        })
    }
}
