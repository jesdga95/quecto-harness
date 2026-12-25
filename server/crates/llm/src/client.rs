use crate::registry::{lookup, protocol_names};
use crate::stream::{self, Sink};
use crate::{
    Backend, ChatRequest, Error, ErrorKind, Future, Info, Model, OnEvent, Props, Ready, Reply,
};
use gohttp::{Options, Request, Response};
use gostd::quote;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How much of a failing response is kept for the message.
const MAX_ERROR_BODY: usize = 8 << 10;
pub(crate) const MAX_BODY: usize = 32 << 20;

/// How long a reply may stay silent before it is abandoned: until it carries
/// output, which covers prompt processing, and after that.
const FIRST_EVENT: Duration = Duration::from_secs(5 * 60);
const IDLE: Duration = Duration::from_secs(90);

/// The model server at one address, and the protocol it speaks. There is no
/// limit on a whole reply, which can run for many minutes; a caller that wants
/// one cancels the token.
#[derive(Debug, Clone)]
pub struct Client {
    pub(crate) base_url: String,
    token: String,
    protocol: String,
    http: gohttp::Client,
    first_event: Duration,
    idle: Duration,
}

impl Client {
    pub fn new(base_url: &str, token: &str, protocol: &str) -> Self {
        Client {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            protocol: protocol.to_owned(),
            http: gohttp::Client::new(&Options {
                connect_timeout: None,
                tls_timeout: None,
                header_timeout: Some(FIRST_EVENT),
                max_idle_per_host: 4,
            }),
            first_event: FIRST_EVENT,
            idle: IDLE,
        }
    }

    /// Sets how long a reply may stay silent before it carries output, and after.
    #[must_use]
    pub fn with_silence(mut self, first_event: Duration, idle: Duration) -> Self {
        (self.first_event, self.idle) = (first_event, idle);
        self
    }

    /// Closes the connections no request is using.
    pub fn close_idle(&self) {
        self.http.close_idle();
    }

    fn backend(&self) -> Box<dyn Backend> {
        match lookup(&self.protocol) {
            Some(spec) => (spec.new)(self.clone()),
            None => Box::new(Unknown(self.protocol.clone())),
        }
    }

    /// Sends one request with the protocol's credentials, repeating it once
    /// when a kept-alive connection had been closed underneath it.
    pub(crate) async fn send(
        &self,
        cancel: &CancellationToken,
        mut req: Request,
    ) -> Result<Response, gohttp::Error> {
        if !self.token.is_empty() {
            req = match lookup(&self.protocol).and_then(|s| s.key_header) {
                Some(name) => req.header(name, &self.token),
                None => req.header("authorization", format!("Bearer {}", self.token)),
            };
        }
        match self.http.send(cancel, &req).await {
            Err(e) if e.closed_underneath() && !cancel.is_cancelled() => {
                self.http.close_idle();
                self.http.send(cancel, &req).await
            }
            sent => sent,
        }
    }

    /// Reads one JSON response. A refusal and a body that cannot be read are
    /// both errors naming the operation.
    pub(crate) async fn get_json<T: gostd::Field + Default>(
        &self,
        cancel: &CancellationToken,
        op: &'static str,
        model: &str,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<T, Error> {
        let failed = |e: &gohttp::Error| Error::transport(op, &self.base_url, e);
        let mut req = Request::get(url);
        for (name, value) in headers {
            req = req.header(name, *value);
        }
        let mut resp = self
            .send(cancel, req.header("accept", "application/json"))
            .await
            .map_err(|e| failed(&e))?;
        if !resp.ok() {
            return Err(self.refusal(cancel, op, model, resp).await);
        }
        let (body, stopped) = resp.body.read(cancel, MAX_BODY).await;
        if let Some(e) = stopped {
            return Err(failed(&e));
        }
        gostd::from_slice(&body).map_err(|_| self.unreadable(op))
    }

    pub(crate) fn unreadable(&self, op: &'static str) -> Error {
        let message = format!(
            "The model server sent a reply that could not be read: check that {} is a model server",
            self.base_url
        );
        Error::new(ErrorKind::Malformed, op, message)
    }

    async fn refusal(
        &self,
        cancel: &CancellationToken,
        op: &'static str,
        model: &str,
        mut resp: Response,
    ) -> Error {
        let wait = resp.header("retry-after");
        let (body, _) = resp.body.read(cancel, MAX_ERROR_BODY).await;
        Error::refused(op, &self.base_url, model, resp.status, body).with_retry_after(&wait)
    }

    /// Sends one rendered request and decodes the reply with a sink. Events
    /// are handed on from the read loop in stream order.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn stream<S: Sink>(
        &self,
        cancel: &CancellationToken,
        path: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
        model: &str,
        sink: S,
        on: OnEvent<'_>,
    ) -> (Reply, Result<(), Error>) {
        let mut req = Request::post(format!("{}{path}", self.base_url), body);
        for (name, value) in headers {
            req = req.header(name, *value);
        }
        let req = req
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("cache-control", "no-store");
        let resp = match self.send(cancel, req).await {
            Ok(resp) if resp.ok() => resp,
            Ok(resp) => {
                let refused = self.refusal(cancel, "chat", model, resp).await;
                return (Reply::default(), Err(refused));
            }
            Err(e) => {
                let failed = Error::transport("chat", &self.base_url, &e);
                return (Reply::default(), Err(failed));
            }
        };
        stream::read(cancel, resp, (self.first_event, self.idle), sink, on).await
    }
}

impl Backend for Client {
    fn detect<'a>(&'a self, cancel: &'a CancellationToken) -> Future<'a, Result<Info, Error>> {
        Box::pin(async move { self.backend().detect(cancel).await })
    }

    fn models<'a>(
        &'a self,
        cancel: &'a CancellationToken,
    ) -> Future<'a, Result<Vec<Model>, Error>> {
        Box::pin(async move { self.backend().models(cancel).await })
    }

    fn prepare<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Ready, Error>> {
        Box::pin(async move { self.backend().prepare(cancel, model).await })
    }

    fn props<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Props, Error>> {
        Box::pin(async move { self.backend().props(cancel, model).await })
    }

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(async move { self.backend().chat(cancel, req, on).await })
    }

    fn answer_now<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        request_id: &'a str,
    ) -> Future<'a, Result<bool, Error>> {
        Box::pin(async move { self.backend().answer_now(cancel, request_id).await })
    }
}

/// Answers for a protocol nothing registered, which is a bad request rather
/// than a server failure.
struct Unknown(String);

impl Unknown {
    fn refuse<'a, T: Send + 'a>(&self) -> Future<'a, Result<T, Error>> {
        let e = self.error();
        Box::pin(async { Err(e) })
    }

    fn error(&self) -> Error {
        let message = format!(
            "Protocol {} is not {}: pick another in the agent settings",
            quote(&self.0),
            protocol_names()
        );
        Error::new(ErrorKind::BadRequest, "protocol", message)
    }
}

impl Backend for Unknown {
    fn detect<'a>(&'a self, _: &'a CancellationToken) -> Future<'a, Result<Info, Error>> {
        self.refuse()
    }
    fn models<'a>(&'a self, _: &'a CancellationToken) -> Future<'a, Result<Vec<Model>, Error>> {
        self.refuse()
    }
    fn prepare<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
    ) -> Future<'a, Result<Ready, Error>> {
        self.refuse()
    }
    fn props<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a str,
    ) -> Future<'a, Result<Props, Error>> {
        self.refuse()
    }
    fn chat<'a>(
        &'a self,
        _: &'a CancellationToken,
        _: &'a ChatRequest,
        _: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        let e = self.error();
        Box::pin(async { (Reply::default(), Err(e)) })
    }
}
