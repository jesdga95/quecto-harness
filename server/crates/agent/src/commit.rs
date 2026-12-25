//! A commit message asked of the session's model, over the session's own
//! conversation so the server keeps that prefix cached.

use crate::session::Session;
use crate::{Engine, Error, error as err};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Bounds on the request: its time, the reply, which leaves room for thinking
/// ahead of a summary, and the most of the diff it carries.
const DRAFT_TIMEOUT: Duration = Duration::from_secs(120);
const DRAFT_TOKENS: i64 = 2048;
const DRAFT_CHARS: usize = 24000;

/// The first line of a reply and the rest, without the fence or quotes a model
/// wraps a message in.
fn split_message(reply: &str) -> (String, String) {
    let mut text = gostd::trim(reply);
    if let Some(rest) = text.strip_prefix("```") {
        text = rest.split_once('\n').map_or(rest, |(_, after)| after);
        let trimmed = gostd::trim(text);
        text = trimmed.strip_suffix("```").unwrap_or(trimmed);
    }
    let text = gostd::trim(text);
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let summary = gostd::trim(first).trim_matches(['"', '\'', '`', '*', '#']);
    (
        gostd::trim(summary).to_owned(),
        gostd::trim(rest).to_owned(),
    )
}

impl Engine {
    /// Loads nothing: a session whose model has not been made ready is refused.
    pub(crate) fn commit_message(
        self: &Arc<Self>,
        cancel: &CancellationToken,
        id: &str,
        diff: &str,
        recent: &[String],
    ) -> Result<(String, String), Error> {
        let s: Arc<Session> = self.session(id)?;
        let a = self.point(&s)?;
        if !s.lock().prepared {
            return Err(err::not_ready());
        }
        let cut = diff.len() > DRAFT_CHARS;
        let diff = gostd::text::cut(diff, DRAFT_CHARS);
        let brief = self.brief_for(cancel, &s, &self.cfg.config());
        let mut messages = self.messages(&s, &a, &brief);
        messages.push(llm::Message::new(
            "user",
            prompts::commit_message(diff, recent, cut),
        ));
        let caps = s.lock().caps.clone();
        let mut request =
            crate::turn::request_for(&a, messages, tools::schemas(&brief.offer), caps);
        request.max_tokens = DRAFT_TOKENS;
        request.session.clone_from(&s.id);

        let (cancel, _timer) = self.timed(cancel, DRAFT_TIMEOUT);
        let back = self.backends.for_agent(&a);
        let (reply, sent) = self
            .handle
            .block_on(back.chat(&cancel, &request, &mut |_| Ok(())));
        sent.map_err(|e| Error::new(crate::Class::Model, e.message))?;
        let (summary, body) = split_message(&reply.content);
        if summary.is_empty() {
            return Err(err::no_draft());
        }
        Ok((summary, body))
    }
}
