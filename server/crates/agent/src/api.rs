//! The engine as the HTTP layer drives it.

use crate::engine::steer_view;
use crate::{
    Answer, Boxed, Breakdown, Engine, Error, Process, Question, Reply, ReplyCall, Sent, SessionRef,
    Steer, TurnState, View, error as err,
};
use config::{Effort, Mode, WorkMode};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

impl engine_api::Engine for Engine {
    fn create(&self, project: &str) -> Result<(store::Session, TurnState), Error> {
        let s = self.start_session(project)?;
        let inner = s.lock();
        Ok((inner.snapshot(), inner.state.clone()))
    }

    fn get(&self, id: &str) -> Result<SessionRef, Error> {
        let s = self.session(id)?;
        let project = s.lock().doc.project.clone();
        Ok(SessionRef {
            id: s.id.clone(),
            project,
        })
    }

    fn open(&self, id: &str) -> Result<SessionRef, Error> {
        self.reopen(id)?;
        engine_api::Engine::get(self, id)
    }

    fn view(&self, id: &str, mark: &dyn Fn() -> i64) -> Result<View, Error> {
        let s = self.session(id)?;
        let inner = s.lock();
        let reply = inner.live.as_ref().map(|live| {
            let calls = live.calls.iter().map(|c| ReplyCall {
                index: c.index,
                id: c.id.clone(),
                name: c.name.clone(),
                arguments: c.arguments.clone(),
            });
            let calls: Vec<ReplyCall> = calls.collect();
            Reply {
                content: live.content.clone(),
                reasoning: live.reasoning.clone(),
                tool_calls: (!calls.is_empty()).then_some(calls),
                since: live.since,
                answer_now: inner.answer.is_some(),
            }
        });
        Ok(View {
            doc: inner.snapshot(),
            state: inner.state.clone(),
            fill: inner.compute_fill(),
            reply,
            seq: mark(),
        })
    }

    fn snapshot(&self, id: &str) -> Result<(store::Session, TurnState), Error> {
        let s = self.session(id)?;
        let inner = s.lock();
        Ok((inner.snapshot(), inner.state.clone()))
    }

    fn compactable(&self, id: &str) -> bool {
        self.session(id).is_ok_and(|s| s.lock().compactable())
    }

    fn breakdown(&self, id: &str) -> Option<Breakdown> {
        self.session(id).ok()?.lock().breakdown()
    }

    fn steers(&self, id: &str) -> Vec<Steer> {
        let Ok(s) = self.session(id) else {
            return Vec::new();
        };
        let inner = s.lock();
        inner.steers.iter().map(steer_view).collect()
    }

    fn send(&self, id: &str, text: &str, files: &[String]) -> Result<Sent, Error> {
        self.send_message_in(id, text, files)
    }

    fn edit_steer(&self, id: &str, steer: &str, text: &str) -> Result<(), Error> {
        self.change_steer(id, steer, text)
    }

    fn delete_steer(&self, id: &str, steer: &str) -> Result<String, Error> {
        self.remove_steer(id, steer)
    }

    fn send_now(&self, id: &str, steer: &str) -> Result<bool, Error> {
        self.cut_for(id, steer)
    }

    fn resend(&self, id: &str, seq: i64, text: Option<&str>) -> Result<i64, Error> {
        self.send_again(id, seq, text)
    }

    fn stop(&self, id: &str) -> Result<TurnState, Error> {
        self.halt(id)
    }

    fn answer_now<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        id: &'a str,
    ) -> Boxed<'a, Result<bool, Error>> {
        Box::pin(async move {
            // A session with a request under way is held in memory.
            let target = self.held(id).and_then(|s| s.lock().answer.clone());
            let Some(target) = target else {
                return Ok(false);
            };
            let asked = target.back.answer_now(cancel, &target.id).await;
            asked.map_err(|e| Error::new(crate::Class::Model, e.message))
        })
    }

    fn draft_commit<'a>(
        &'a self,
        cancel: &'a CancellationToken,
        id: &'a str,
        diff: &'a str,
        recent: &'a [String],
    ) -> Boxed<'a, Result<(String, String), Error>> {
        let engine = self.arc();
        let (cancel, id, diff) = (cancel.clone(), id.to_owned(), diff.to_owned());
        let recent = recent.to_vec();
        Box::pin(async move {
            let work = move || engine.commit_message(&cancel, &id, &diff, &recent);
            let done = self.handle.spawn_blocking(work).await;
            done.unwrap_or_else(|_| Err(err::no_draft()))
        })
    }

    fn compact(&self, id: &str) -> Result<(), Error> {
        self.compact_now(id)
    }

    fn rename(&self, id: &str, title: &str) -> Result<(), Error> {
        self.retitle(id, title)
    }

    fn delete(&self, id: &str) -> Result<(), Error> {
        self.remove(id)
    }

    fn set_mode(&self, id: &str, mode: WorkMode) -> Result<(), Error> {
        self.change_mode(id, mode)
    }

    fn set_effort(&self, id: &str, effort: Effort) -> Result<(), Error> {
        self.change_effort(id, effort)
    }

    fn set_routine_mode(&self, id: &str, mode: Mode) -> Result<(), Error> {
        self.change_routine_mode(id, mode)
    }

    fn processes(&self, id: &str) -> Vec<Process> {
        self.procs.list(id)
    }

    fn stop_process(&self, id: &str, process: &str) -> Result<(), Error> {
        self.procs.stop(id, process).map_err(err::invalid)
    }

    fn process_output(
        &self,
        id: &str,
        process: &str,
        limit: usize,
    ) -> Option<(Process, String, bool)> {
        self.procs.output(id, process, limit)
    }

    fn shell_action(&self, id: &str, call: &str, action: &str) -> Result<(), Error> {
        self.act_on_shell(id, call, action)
    }

    fn busy(&self) -> BTreeMap<String, TurnState> {
        self.busy_states()
    }

    fn background(&self) -> BTreeMap<String, i64> {
        self.procs.background().into_iter().collect()
    }

    fn live_state(&self, id: &str) -> TurnState {
        self.state_held(id)
    }

    fn live_fill(&self, id: &str) -> Option<i64> {
        self.held(id).map(|s| s.lock().compute_fill())
    }

    fn state(&self, id: &str) -> TurnState {
        self.session(id).map_or(TurnState::Idle, |s| s.state())
    }

    fn open_question(&self, question: &str) -> Option<Question> {
        self.asks.lookup(question)
    }

    fn pending_question(&self, session: &str) -> Option<Question> {
        self.asks.pending(session)
    }

    fn answer(&self, question: &str, answer: Answer) -> Result<(), Error> {
        self.asks.answer(question, answer)
    }

    fn set_agent(&self) {
        self.follow_agent();
    }

    fn forget(&self, agent: &str) {
        self.forget_agent(agent);
    }

    fn wait(&self, limit: Duration) {
        self.drain(limit);
    }
}
