use crate::{Caps, ChatRequest, Effort, Error, Event, Features, ModelStatus, Reply, ServerMode};
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

pub type Future<'a, T> = Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Called in stream order while a reply is read. An error ends the request.
pub type OnEvent<'a> = &'a mut (dyn FnMut(Event) -> Result<(), Error> + Send);

/// One protocol a model server speaks. Everything above this crate works in
/// these six calls and never learns which kind of server answered. Cancelling
/// the token ends a call with a cancelled error and closes its connection.
pub trait Backend: Send + Sync {
    fn detect<'a>(&'a self, cancel: &'a CancellationToken) -> Future<'a, Result<Info, Error>>;

    fn models<'a>(&'a self, cancel: &'a CancellationToken)
    -> Future<'a, Result<Vec<Model>, Error>>;

    /// Makes a model answerable and reports what it answers. This is the one
    /// call that may load a model. A server with nothing to start keeps this
    /// one, which reports what its model list says.
    fn prepare<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Ready, Error>> {
        Box::pin(async move { Ok(self.props(cancel, model).await?.ready("models")) })
    }

    fn props<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        model: &'a str,
    ) -> Future<'a, Result<Props, Error>>;

    /// Streams one reply. What arrived is returned beside an error, too.
    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)>;

    /// Asks the server to end the thinking of the request sent under this id.
    /// False when there was nothing to end or no way to ask.
    fn answer_now<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        request_id: &'a str,
    ) -> Future<'a, Result<bool, Error>> {
        let _ = (cancel, request_id);
        Box::pin(async { Ok(false) })
    }
}

/// What one probe tells about the server as a whole. Autoload is a router's;
/// model and n_ctx are set by a server that holds exactly one model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub mode: ServerMode,
    pub build: String,
    pub autoload: bool,
    pub model: String,
    pub n_ctx: i64,
}

/// One entry of the model list. `ctx_hint` is a per-slot context size and
/// `ctx_source` says where it came from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub id: String,
    pub status: ModelStatus,
    pub failed: bool,
    pub exit_code: i64,
    pub modalities: Vec<String>,
    pub ctx_hint: i64,
    pub ctx_source: String,
    /// The levels the model takes, auto included. None when the server does
    /// not say, which offers every level.
    pub efforts: Option<Vec<Effort>>,
}

/// What one model reports about itself. `n_ctx` is per slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Props {
    pub model: String,
    pub n_ctx: i64,
    pub total_slots: i64,
    pub build: String,
    pub sleeping: bool,
    pub caps: Caps,
    pub features: Features,
}

/// What a session needs to know about a model before it can talk to it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ready {
    pub n_ctx: i64,
    pub source: String,
    pub caps: Caps,
    pub features: Features,
}

impl Props {
    /// Source names the endpoint the context size came from. A server that
    /// reports none leaves both empty.
    pub fn ready(self, source: &str) -> Ready {
        let known = self.n_ctx > 0;
        Ready {
            n_ctx: if known { self.n_ctx } else { 0 },
            source: if known {
                source.to_owned()
            } else {
                String::new()
            },
            caps: self.caps,
            features: self.features,
        }
    }
}
