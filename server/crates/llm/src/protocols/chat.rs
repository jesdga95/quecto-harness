use super::completions::{self, CHAT_PATH, State, base_body, is_overflow};
use crate::registry::{Spec, sampling};
use crate::{Backend, ChatRequest, Client, Effort, Error, Future, OnEvent, Reply};
use tokio_util::sync::CancellationToken;

inventory::submit! {
    Spec {
        name: "chat",
        label: "Chat",
        hint: "Any OpenAI-compatible chat completions endpoint.",
        sampling: &[sampling::TEMPERATURE, sampling::TOP_P, sampling::SEED],
        order: 30,
        default: false,
        key_header: None,
        new: |c| Box::new(Chat(c)),
    }
}

/// Any server that speaks the OpenAI chat API and nothing more: one model
/// list, one chat endpoint, and no way to ask what a model is doing.
struct Chat(Client);

impl Backend for Chat {
    completions::described_by_list!();

    fn chat<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        req: &'a ChatRequest,
        on: OnEvent<'a>,
    ) -> Future<'a, (Reply, Result<(), Error>)> {
        Box::pin(async move {
            let body = match build_body(req) {
                Ok(body) => body,
                Err(e) => return (Reply::default(), Err(Error::build(e))),
            };
            let sent = self.0.stream(
                cancel,
                CHAT_PATH,
                body,
                &[],
                &req.model,
                State::default(),
                on,
            );
            let (reply, end) = sent.await;
            (reply, end.map_err(|e| e.mark_overflow(is_overflow)))
        })
    }
}

/// Renders the wire request. Thinking travels as reasoning_effort, with "none"
/// for off. A server that does not take the level refuses the request.
pub(crate) fn build_body(req: &ChatRequest) -> Result<Vec<u8>, String> {
    let mut body = base_body(req)?;
    match &req.effort {
        Effort::Auto => {}
        Effort::Off => body.set("reasoning_effort", "none"),
        level => body.set("reasoning_effort", level),
    }
    Ok(body.into_bytes())
}
