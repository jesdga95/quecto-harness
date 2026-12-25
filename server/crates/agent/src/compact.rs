//! Replaces the in-context set with one summary of everything but the latest
//! messages, which stay word for word. A failure leaves the history untouched.

use crate::brief::Brief;
use crate::error as err;
use crate::session::{CHARS_PER_TOKEN, Session, meta};
use crate::todos::render_todos;
use crate::turn::{TurnClock, failure, request_for};
use crate::usage::call_usage;
use crate::{Engine, Error, Event, TurnState};
use config::Agent;
use llm::ErrorKind;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Instant;
use store::Entry;
use tokio_util::sync::CancellationToken;

/// A tool result is never cut below this many bytes.
const SHORTEST_RESULT: usize = 1000;

fn is_result(m: &llm::Message) -> bool {
    m.role == "tool" && m.parts.is_empty()
}

/// Cuts the longest tool results to one length, so that together they hold
/// about `room` bytes. False when none was long enough to cut.
fn shorten_results(messages: &mut [llm::Message], room: usize) -> bool {
    let results = || messages.iter().filter(|m| is_result(m));
    let mut sizes: Vec<usize> = results().map(|m| m.content.len()).collect();
    sizes.sort_unstable();
    let (mut left, mut limit) = (room, usize::MAX);
    for (i, size) in sizes.iter().enumerate() {
        let share = left / (sizes.len() - i);
        if *size > share {
            limit = share.max(SHORTEST_RESULT);
            break;
        }
        left -= size;
    }
    let mut cut = false;
    for m in messages.iter_mut().filter(|m| is_result(m)) {
        let (text, _) = tools::truncate(&m.content, limit);
        // The note on what was left out can outweigh a small cut.
        if text.len() < m.content.len() {
            m.content = text;
            cut = true;
        }
    }
    cut
}

impl Engine {
    /// Compacts an idle session on a thread of its own.
    pub(crate) fn compact_now(&self, id: &str) -> Result<(), Error> {
        let s = self.session(id)?;
        // Resolved before the session is marked busy, so a harness with no
        // agent refuses here.
        let a = self.point(&s)?;
        let cancel = {
            let mut inner = s.lock();
            if inner.state != TurnState::Idle {
                return Err(err::busy());
            }
            if !inner.compactable() {
                return Err(err::too_short());
            }
            inner.state = TurnState::Compacting;
            let cancel = self.shutdown.child_token();
            inner.cancel = Some(cancel.clone());
            cancel
        };
        self.announce(&s, &TurnState::Compacting);
        let engine = self.arc();
        self.spawn(move || engine.compact_alone(&cancel, &s, &a));
        Ok(())
    }

    fn compact_alone(&self, cancel: &CancellationToken, s: &Arc<Session>, a: &Agent) {
        let brief = self.brief_for(cancel, s, &self.cfg.config());
        let caps = s.lock().caps.clone();
        let back = self.backends.for_agent(a);
        if let Err(e) = self.summarise(cancel, s, &back, a, &brief, caps, true) {
            self.end_with_error(s, &e, &TurnClock::default(), None);
            return;
        }
        self.finish(s, TurnState::Idle, "", 0, None);
        // A message typed meanwhile has no turn to join.
        self.flush_steer(s);
    }

    /// How much text the tool results of a refused request could hold, by the
    /// smaller of what they do hold and the window.
    fn results_room(&self, s: &Session, a: &Agent, messages: &[llm::Message]) -> usize {
        let held = messages.iter().filter(|m| is_result(m));
        let held = held.map(|m| m.content.len()).sum();
        let inner = s.lock();
        let (window, _) = a.window(inner.doc.n_ctx, &inner.doc.n_ctx_source);
        match usize::try_from(window * CHARS_PER_TOKEN) {
            Ok(window) if window > 0 => window.min(held),
            _ => held,
        }
    }

    /// The request carries the turn's tools and effort, which a template renders at the
    /// head of the prompt. With `whole` it sends the conversation as the server holds
    /// it; without, it stops where the kept messages begin.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn summarise(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        back: &Arc<dyn llm::Backend>,
        a: &Agent,
        brief: &Brief,
        caps: llm::Caps,
        whole: bool,
    ) -> Result<(), llm::Error> {
        let (before, start, kept, tail_seq) = {
            let inner = s.lock();
            let start = inner.tail_start();
            let entry = inner.doc.entries.get(start);
            (
                inner.compute_fill(),
                start,
                entry.is_some(),
                entry.map_or(0, |e| e.seq),
            )
        };
        // A summary of the whole conversation covers the kept messages too, so
        // it is not told they follow it.
        let mut messages = self.messages_until(s, a, brief, (!whole).then_some(start));
        messages.push(llm::Message::new("user", prompts::compact(kept && !whole)));
        let mut request = request_for(a, messages, tools::schemas(&brief.offer), caps);

        let mut room = None;
        let (reply, sent) = loop {
            let sent = Instant::now();
            let (reply, result) =
                self.handle
                    .block_on(back.chat(cancel, &request, &mut |_| Ok(())));
            let Err(e) = result else {
                break (reply, sent);
            };
            if e.kind != ErrorKind::ContextOverflow {
                return Err(e);
            }
            // Only this request is shortened. The results leave the context
            // with the summary, so no later request repeats the cut.
            let half = room.unwrap_or_else(|| self.results_room(s, a, &request.messages)) / 2;
            room = Some(half);
            if !shorten_results(&mut request.messages, half) {
                return Err(e);
            }
        };
        let mut usage = call_usage(&reply, sent, None, self.schema_tokens(s), false);
        usage.compaction = true;
        let summary = gostd::trim(&reply.content).to_owned();
        if llm::cut_off(&reply.finish_reason) {
            return Err(failure(
                "The summary was cut off at the token limit: raise the agent's max tokens, or compact sooner",
            ));
        }
        if summary.is_empty() {
            return Err(failure(if reply.tool_calls.is_empty() {
                "The model returned an empty summary: try again or start a new session"
            } else {
                "The model called a tool instead of writing a summary: try again or start a new session"
            }));
        }

        let (after, seq) = {
            let mut inner = s.lock();
            // Found again by number, since the turn may have appended since.
            for e in inner.doc.entries.iter_mut() {
                if !kept || e.seq < tail_seq {
                    e.in_context = false;
                }
            }
            inner.doc.compactions += 1;
            let mut fields = meta([
                ("before", json!(before)),
                ("n", json!(inner.doc.compactions)),
            ]);
            if kept {
                fields.insert("tail".into(), json!(tail_seq));
            }
            // The summarised messages may hold what the work still needs.
            let mode = inner.mode_at(tail_seq, kept);
            fields.insert("mode".into(), json!(mode.as_str()));
            let carry = inner.carry_for(&mode, brief, tail_seq, kept);
            if !carry.is_empty() {
                fields.insert("carry".into(), Value::String(carry));
            }
            // Kept as it stood, so the message does not change under the
            // prompt cache as steps are marked.
            if inner.carries_todos() {
                fields.insert("todos".into(), json!(render_todos(&inner.doc.todos)));
            }
            let last = inner.doc.entries.iter().rev().find(|e| e.kind == "user");
            if let Some(last) = last.filter(|e| !kept || e.seq < tail_seq) {
                let content = json!(last.content);
                fields.insert("last_user".into(), content);
            }
            self.load_memory(s, &mut inner);
            let at = inner.append(Entry {
                kind: "compaction".into(),
                role: "user".into(),
                content: summary.clone(),
                in_context: true,
                visible: true,
                meta: fields,
                usage: Some(usage),
                ..Entry::default()
            });
            let after = inner.compute_fill();
            inner.doc.entries[at]
                .meta
                .insert("after".into(), json!(after));
            (after, inner.doc.entries[at].seq)
        };
        self.save(s);
        let event = Event::new("compacted")
            .field("before", &before)
            .field("after", &after)
            .field("summary", &summary)
            .field("entry", &seq);
        self.publish(&s.id, event);
        Ok(())
    }
}
