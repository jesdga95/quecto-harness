//! The background commands of every session. It publishes their tail and tells
//! the conversation when one ends. Each command is followed by a thread.

use crate::session::{Meta, Sender, meta};
use crate::{Engine, Event, Process};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// How many lines of a command the app and the model can see at once, and
/// the most bytes of one line.
const TAIL_LINES: usize = 200;
const TAIL_LINE_MAX: usize = 2000;

/// The most bytes of output an exit notice or a listing shows the model.
const NOTICE_MAX: usize = 4000;

pub(crate) const TAIL_INDENT: &str = "  ";

/// How long a tail waits before it is sent.
const TAIL_WINDOW: Duration = Duration::from_millis(250);

/// How many commands one session may have running at once.
const MAX_BACKGROUND: usize = 8;

struct View {
    record: Process,
    tail: Vec<String>,
    pending: Vec<String>,
    stopped: bool,
    silent: bool,
    /// A bash call is still waiting on it: nothing is told about it, and its
    /// end is the call's result.
    watched: bool,
    /// Its start has been published, so its output may be.
    announced: bool,
}

/// One command and what is known about it.
pub(crate) struct Running {
    view: Mutex<View>,
    handle: OnceLock<tools::Proc>,
    /// Cancelled once the command has ended and `code` is set.
    pub done: CancellationToken,
    code: AtomicI32,
    /// Zero is no signal.
    signal: AtomicI32,
    timed: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Running {
    fn new(session: &str, call: &str, command: &str, watched: bool) -> Arc<Running> {
        Arc::new(Running {
            view: Mutex::new(View {
                record: Process {
                    id: String::new(),
                    session: session.to_owned(),
                    call: call.to_owned(),
                    command: command.to_owned(),
                    pid: 0,
                    status: "running".into(),
                    started_at: unix_millis(),
                    ended_at: 0,
                    exit_code: None,
                    bytes: 0,
                    tail: None,
                    truncated: false,
                    spill: String::new(),
                },
                tail: Vec::new(),
                pending: Vec::new(),
                stopped: false,
                silent: false,
                watched,
                announced: !watched,
            }),
            handle: OnceLock::new(),
            done: CancellationToken::new(),
            code: AtomicI32::new(0),
            signal: AtomicI32::new(0),
            timed: AtomicBool::new(false),
        })
    }

    pub fn handle(&self) -> &tools::Proc {
        // Set before the command is shared.
        self.handle
            .get()
            .expect("a command is started before it is used")
    }

    /// How the command ended, once `done` is cancelled.
    pub fn exit(&self) -> tools::Exit {
        tools::Exit {
            code: self.code.load(Ordering::Acquire),
            signal: Some(self.signal.load(Ordering::Acquire)).filter(|&s| s != 0),
            timed_out: self.timed.load(Ordering::Acquire),
            stopped: false,
        }
    }

    /// The record with its tail.
    pub fn record(&self) -> Process {
        let v = lock(&self.view);
        Process {
            tail: Some(v.tail.clone()),
            ..v.record.clone()
        }
    }

    fn started(&self, handle: tools::Proc) {
        let mut v = lock(&self.view);
        v.record.pid = i64::from(handle.pid());
        v.record.spill = handle.spill_path().unwrap_or_default().to_owned();
        let _ = self.handle.set(handle);
    }

    fn is_running(&self) -> bool {
        lock(&self.view).record.status == "running"
    }

    /// Records one line of output and queues it for the next tail event.
    fn line(&self, line: &str) {
        let shown = screen_line(line);
        let mut v = lock(&self.view);
        if shown != line {
            v.record.truncated = true;
        }
        if v.tail.len() >= TAIL_LINES {
            v.tail.remove(0);
            v.record.truncated = true;
        }
        v.tail.push(shown.clone());
        if !v.watched {
            // A page keeps no more than the tail, and a flood of lines left
            // waiting grows faster than it can be sent.
            if v.pending.len() >= TAIL_LINES {
                v.pending.remove(0);
            }
            v.pending.push(shown);
        }
    }
}

#[derive(Default)]
struct Held {
    /// In the order they were listed.
    list: Vec<(String, Arc<Running>)>,
    next: u64,
}

/// The commands of every session.
pub(crate) struct Registry {
    engine: Weak<Engine>,
    handle: tokio::runtime::Handle,
    held: Mutex<Held>,
    /// Held while an exit notice is weighed and delivered, and by a silent
    /// stop, so a notice lands before the stop or not at all.
    notices: Mutex<()>,
    /// The commands whose end has not been told yet.
    following: (Mutex<usize>, Condvar),
}

impl Registry {
    pub fn new(engine: Weak<Engine>, handle: tokio::runtime::Handle) -> Arc<Registry> {
        Arc::new(Registry {
            engine,
            handle,
            held: Mutex::default(),
            notices: Mutex::default(),
            following: Default::default(),
        })
    }

    fn publish(&self, session: &str, event: Event) {
        if let Some(engine) = self.engine.upgrade() {
            engine.publish(session, event);
        }
    }

    fn all(&self) -> Vec<Arc<Running>> {
        lock(&self.held)
            .list
            .iter()
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn running(&self, session: &str) -> i64 {
        let live = self.all().into_iter().filter(|p| {
            let v = lock(&p.view);
            v.record.session == session && v.record.status == "running"
        });
        live.count() as i64
    }

    fn find(&self, session: &str, id: &str) -> Option<Arc<Running>> {
        let held = lock(&self.held);
        let found = held.list.iter().find(|(i, _)| i == id);
        found
            .map(|(_, p)| p.clone())
            .filter(|p| lock(&p.view).record.session == session)
    }

    fn launch(
        self: &Arc<Self>,
        runner: &tools::Runner,
        pr: &Arc<Running>,
        cancel: &CancellationToken,
        args: &tools::RunShellArgs,
        watched: bool,
    ) -> Result<(), String> {
        let line = pr.clone();
        let on_line: tools::OnLine = Box::new(move |text: &str| line.line(text));
        let _inside = self.handle.enter();
        let handle = if watched {
            runner.watch_shell(cancel, args, Some(on_line))?
        } else {
            runner.spawn_shell(cancel, args, Some(on_line))?
        };
        pr.started(handle);
        Ok(())
    }

    /// Waits for the command on a thread of its own, sending its tail at most
    /// once per window.
    fn follow(self: &Arc<Self>, pr: Arc<Running>) {
        let registry = self.clone();
        *lock(&self.following.0) += 1;
        std::thread::spawn(move || {
            let _followed = Followed(registry.clone());
            let exit = registry.handle.block_on(async {
                let wait = pr.handle().wait();
                tokio::pin!(wait);
                let mut tick = tokio::time::interval(TAIL_WINDOW);
                loop {
                    tokio::select! {
                        biased;
                        exit = &mut wait => break exit,
                        _ = tick.tick() => registry.send(&pr),
                    }
                }
            });
            registry.finish(&pr, exit);
        });
    }

    /// Blocks until the end of every command has been told, up to a deadline.
    pub fn wait_followed(&self, until: Instant) {
        let (count, ended) = &self.following;
        let mut held = lock(count);
        while *held > 0 {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                return;
            };
            let waited = ended.wait_timeout(held, left);
            held = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Runs a command in the background.
    pub fn start(
        self: &Arc<Self>,
        cancel: &CancellationToken,
        runner: &tools::Runner,
        session: &str,
        call: &str,
        args: &tools::RunShellArgs,
    ) -> Result<Process, String> {
        let live = self.running(session);
        if live >= MAX_BACKGROUND as i64 {
            return Err(format!(
                "session {session} already has {MAX_BACKGROUND} commands running in the background"
            ));
        }
        let id = {
            let mut held = lock(&self.held);
            held.next += 1;
            format!("p-{}", held.next)
        };
        let pr = Running::new(session, call, &args.command, false);
        lock(&pr.view).record.id.clone_from(&id);
        self.launch(runner, &pr, cancel, args, false)?;
        lock(&self.held).list.push((id, pr.clone()));
        let record = pr.record();
        self.publish_start(&record);
        self.follow(pr);
        Ok(record)
    }

    /// Starts a command for a bash call that waits on it. It is not listed
    /// unless `promote` moves it to the background.
    pub fn watch(
        self: &Arc<Self>,
        cancel: &CancellationToken,
        runner: &tools::Runner,
        session: &str,
        call: &str,
        args: &tools::RunShellArgs,
    ) -> Result<Arc<Running>, String> {
        let pr = Running::new(session, call, &args.command, true);
        self.launch(runner, &pr, cancel, args, true)?;
        self.follow(pr.clone());
        Ok(pr)
    }

    /// Moves a watched command to the background. False when it has already
    /// ended.
    pub fn promote(&self, pr: &Arc<Running>) -> bool {
        {
            let mut held = lock(&self.held);
            let mut v = lock(&pr.view);
            if v.record.status != "running" {
                return false;
            }
            held.next += 1;
            v.record.id = format!("p-{}", held.next);
            v.watched = false;
            v.pending = v.tail.clone();
            pr.handle().keep();
            held.list.push((v.record.id.clone(), pr.clone()));
        }
        self.publish_start(&pr.record());
        lock(&pr.view).announced = true;
        // The follower sends the rest, unless the command has ended since.
        if !pr.is_running() {
            self.send(pr);
        }
        true
    }

    fn publish_start(&self, record: &Process) {
        let event = Event::new("proc_start")
            .field("id", &record.id)
            .field("call", &record.call)
            .field("command", &record.command)
            .field("pid", &record.pid)
            .field("started_at", &record.started_at)
            .field("spill", &record.spill);
        self.publish(&record.session, event);
        self.publish_count(&record.session);
    }

    fn publish_count(&self, session: &str) {
        let alive = self.running(session);
        self.publish(session, Event::new("procs").field("running", &alive));
    }

    fn send(&self, pr: &Running) {
        let (session, id, lines, truncated) = {
            let mut v = lock(&pr.view);
            if !v.announced || v.pending.is_empty() {
                return;
            }
            let lines = std::mem::take(&mut v.pending);
            (
                v.record.session.clone(),
                v.record.id.clone(),
                lines,
                v.record.truncated,
            )
        };
        let event = Event::new("proc_output")
            .field("id", &id)
            .field("lines", &lines)
            .field("bytes", &pr.handle().total())
            .field("truncated", &truncated);
        self.publish(&session, event);
    }

    /// Closes a command, reports how it ended and tells the conversation. A
    /// watched one only closes: the call waiting on it reports the end.
    fn finish(&self, pr: &Running, exit: tools::Exit) {
        pr.code.store(exit.code, Ordering::Release);
        pr.signal
            .store(exit.signal.unwrap_or_default(), Ordering::Release);
        pr.timed.store(exit.timed_out, Ordering::Release);
        {
            let mut v = lock(&pr.view);
            if v.watched {
                v.record.status = "done".into();
                drop(v);
                pr.done.cancel();
                return;
            }
            let (status, code) = if v.stopped {
                ("stopped", 130)
            } else {
                ("done", i64::from(exit.code))
            };
            v.record.status = status.into();
            v.record.exit_code = Some(code);
            v.record.ended_at = unix_millis();
            v.record.bytes = pr.handle().total() as i64;
        }
        pr.done.cancel();
        self.send(pr);
        let record = pr.record();
        let event = Event::new("proc_end")
            .field("id", &record.id)
            .field("status", &record.status)
            .field("exit_code", &record.exit_code)
            .field("bytes", &record.bytes)
            .field("ended_at", &record.ended_at);
        self.publish(&record.session, event);
        self.publish_count(&record.session);

        let _notice = lock(&self.notices);
        if !lock(&pr.view).silent
            && let Some(engine) = self.engine.upgrade()
        {
            engine.tell_exit(&record);
        }
    }

    pub fn background(&self) -> HashMap<String, i64> {
        let mut out = HashMap::new();
        for pr in self.all() {
            let v = lock(&pr.view);
            if v.record.status == "running" {
                *out.entry(v.record.session.clone()).or_default() += 1;
            }
        }
        out
    }

    /// Ends one command of a session. One already gone is not an error.
    pub fn stop(&self, session: &str, id: &str) -> Result<(), String> {
        let Some(pr) = self.find(session, id) else {
            return Ok(());
        };
        if !pr.is_running() {
            return Ok(());
        }
        lock(&pr.view).stopped = true;
        pr.handle().stop()
    }

    /// Ends every running command of a session. Silent keeps the conversation
    /// from hearing about them, one that ended untold included.
    pub fn stop_all(&self, session: &str, silent: bool) {
        let _notice = silent.then(|| lock(&self.notices));
        let mut targets = Vec::new();
        for pr in self.all() {
            let mut v = lock(&pr.view);
            if v.record.session != session {
                continue;
            }
            v.silent |= silent;
            if v.record.status == "running" && !v.stopped {
                v.stopped = true;
                drop(v);
                targets.push(pr);
            }
        }
        for pr in targets {
            let _ = pr.handle().stop();
        }
    }

    /// A session's commands in the order they were listed.
    pub fn list(&self, session: &str) -> Vec<Process> {
        let records = self.all().into_iter().map(|p| p.record());
        records.filter(|r| r.session == session).collect()
    }

    pub fn output(&self, session: &str, id: &str, limit: usize) -> Option<(Process, String, bool)> {
        let pr = self.find(session, id)?;
        let (out, truncated) = pr.handle().output(limit);
        Some((pr.record(), out, truncated))
    }
}

fn unix_millis() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

/// What a finished command sends back to the conversation.
pub(crate) fn exit_notice(pr: &Process) -> String {
    let (lines, cut) = last_lines(pr.tail.as_deref().unwrap_or_default());
    let lines: Vec<String> = lines.iter().map(|l| format!("{TAIL_INDENT}{l}")).collect();
    prompts::exit_notice(
        &pr.id,
        &pr.command,
        pr.status == "stopped",
        pr.exit_code.unwrap_or_default(),
        &lines,
        cut,
    )
}

/// The end of a tail the model is shown: at most 20 lines and `NOTICE_MAX`
/// bytes. True when lines were left out for the bytes.
pub(crate) fn last_lines(tail: &[String]) -> (Vec<String>, bool) {
    let tail = &tail[tail.len().saturating_sub(20)..];
    let overhead = TAIL_INDENT.len() + 1;
    let (mut size, mut from) = (0, tail.len());
    while from > 0 && size + tail[from - 1].len() + overhead <= NOTICE_MAX {
        from -= 1;
        size += tail[from].len() + overhead;
    }
    if let Some(last) = tail.last().filter(|_| from == tail.len()) {
        return (vec![keep_end(last, NOTICE_MAX - overhead)], true);
    }
    (tail[from..].to_vec(), from > 0)
}

/// What a terminal would still show of a line: what follows the last carriage
/// return, cut to the longest a line may be.
pub(crate) fn screen_line(line: &str) -> String {
    let line = line.trim_end_matches('\r');
    let line = line.rsplit('\r').next().unwrap_or(line);
    keep_end(line, TAIL_LINE_MAX)
}

/// The last `max` bytes of a string, on a character boundary, with the cut
/// marked.
fn keep_end(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let marker = "…";
    let mut cut = s.len() - (max - marker.len());
    while !s.is_char_boundary(cut) {
        cut += 1;
    }
    format!("{marker}{}", &s[cut..])
}

/// Records a finished command on its notice, as a list so that notices queued
/// together keep a record each.
pub(crate) fn proc_meta(pr: &Process) -> Meta {
    let (tail, _) = last_lines(pr.tail.as_deref().unwrap_or_default());
    let mut record = json!({"id": pr.id, "status": pr.status, "tail": tail});
    if let Some(code) = pr.exit_code {
        record["exit_code"] = json!(code);
    }
    meta([("procs", Value::Array(vec![record]))])
}

/// Counts a follower out, whether it returned or panicked.
struct Followed(Arc<Registry>);

impl Drop for Followed {
    fn drop(&mut self) {
        let (count, ended) = &self.0.following;
        *lock(count) -= 1;
        ended.notify_all();
    }
}

impl Engine {
    /// Tells a conversation that one of its commands ended.
    pub(crate) fn tell_exit(&self, record: &Process) {
        let Ok(s) = self.session(&record.session) else {
            return;
        };
        let from = Sender {
            name: "Background process".into(),
            session: String::new(),
        };
        let text = exit_notice(record);
        if let Err(e) = self.deliver(&s, from, &text, Vec::new(), proc_meta(record)) {
            self.publish_error(&record.session, "internal", &e.message);
        }
    }

    /// Ends every background command of a session and of every subagent under
    /// it.
    pub(crate) fn stop_processes(&self, id: &str, silent: bool) {
        self.procs.stop_all(id, silent);
        for s in self.live_sessions() {
            if s.parent == id {
                self.stop_processes(&s.id, silent);
            }
        }
    }
}

#[cfg(test)]
mod flood {
    use super::*;

    #[test]
    fn output_is_not_sent_before_the_start() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let registry = Registry::new(Weak::new(), runtime.handle().clone());
        // As a promotion leaves it until the start is published.
        let pr = Running::new("s", "c", "echo", true);
        {
            let mut v = lock(&pr.view);
            v.watched = false;
            v.pending = vec!["slow".into()];
        }
        registry.send(&pr);
        assert_eq!(lock(&pr.view).pending, ["slow"]);
    }

    #[test]
    fn lines_waiting_to_be_sent_are_no_more_than_the_tail() {
        let pr = Running::new("s", "c", "yes", false);
        for n in 0..TAIL_LINES * 3 {
            pr.line(&n.to_string());
        }
        let v = lock(&pr.view);
        assert_eq!(v.pending, v.tail);
        assert_eq!(v.pending.len(), TAIL_LINES);
        assert!(v.record.truncated);
    }
}
