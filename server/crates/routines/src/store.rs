use crate::{Error, Routine, Run, fail};
use config::Mode;
use gostd::{Time, fs::op_error};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_RUNS: usize = 20;
const EVERY: Duration = Duration::from_secs(30);
/// A run reached later than this was missed.
const LATE: Duration = Duration::from_secs(2 * 60);

/// Starts a conversation for a routine, and says whether one is busy. Both are
/// called on a blocking thread with the store locked, so neither may call the
/// store.
pub trait Runner: Send + Sync {
    /// Returns the session it started, empty for none, and what went wrong.
    fn run_prompt(
        &self,
        project: &str,
        title: &str,
        prompt: &str,
        mode: &Mode,
    ) -> (String, Option<String>);
    fn running(&self, session: &str) -> bool;
}

/// Holds the routines. Every change is written before it is answered, so every
/// method that changes one blocks on the disk.
pub struct Store {
    pub(crate) state: Mutex<State>,
    now: Box<dyn Fn() -> Time + Send + Sync>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) path: String,
    pub(crate) list: Vec<Routine>,
    /// The routines found due and not yet started, and whether each is due only
    /// because it catches up. A pause, a new schedule, turning catch up off or a
    /// deletion takes one out.
    pending: HashMap<String, bool>,
    /// The conversation each routine last started, kept apart from the history so
    /// a skip cannot push it out and a failed write cannot lose it.
    last: HashMap<String, String>,
}

impl Store {
    /// Reads the file. A missing one is no routines.
    pub fn open(path: &str) -> Result<Store, Error> {
        Store::with_clock(path, Time::now)
    }

    pub(crate) fn with_clock(
        path: &str,
        now: impl Fn() -> Time + Send + Sync + 'static,
    ) -> Result<Store, Error> {
        let list: Vec<Routine> = match std::fs::read(path) {
            Ok(raw) => gostd::from_slice(&raw)
                .or_else(|e| fail(format!("Read {path}: {e}: fix the JSON or delete the file")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return fail(format!("Read {path}: {}", op_error("open", path, &e))),
        };
        let started = |r: &Routine| {
            let run = r.runs.iter().find(|run| !run.session.is_empty())?;
            Some((r.id.clone(), run.session.clone()))
        };
        let state = State {
            path: path.to_owned(),
            last: list.iter().filter_map(started).collect(),
            list,
            pending: HashMap::new(),
        };
        Ok(Store {
            state: Mutex::new(state),
            now: Box::new(now),
        })
    }

    pub(crate) fn held(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every routine, in the order they were made.
    pub fn list(&self) -> Vec<Routine> {
        self.held().list.clone()
    }

    /// Adds a routine, or replaces the one with its id, keeping its runs.
    pub fn save(&self, mut r: Routine) -> Result<Routine, Error> {
        r.check()?;
        let mut state = self.held();
        (r.next, r.runs) = (Time::default(), Vec::new());
        if r.enabled {
            let Some(next) = r.after((self.now)()) else {
                return fail("Choose a time in the future");
            };
            r.next = next;
        }
        let mut list = state.list.clone();
        let mut replan = false;
        if r.id.is_empty() {
            r.id = gostd::random::<8>()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            list.push(r.clone());
        } else {
            let i = state.index(&r.id)?;
            let old = std::mem::take(&mut list[i]);
            // A pause, a new schedule or time zone, or catch up turned off for a
            // start that is late drops it. Any other edit applies to it.
            let schedule = |r: &Routine| {
                (
                    r.repeat.clone(),
                    r.time.clone(),
                    r.day,
                    r.date.clone(),
                    r.zone.clone(),
                )
            };
            let late = state.pending.get(&r.id).copied().unwrap_or_default();
            replan = !r.enabled || schedule(&r) != schedule(&old) || (!r.catch_up && late);
            r.runs = old.runs;
            list[i] = r.clone();
        }
        state.write(list)?;
        if replan {
            state.pending.remove(&r.id);
        }
        Ok(r)
    }

    /// Removes a routine. Its conversations stay.
    pub fn delete(&self, id: &str) -> Result<(), Error> {
        let mut state = self.held();
        let i = state.index(id)?;
        let mut list = state.list.clone();
        list.remove(i);
        state.write(list)?;
        state.pending.remove(id);
        state.last.remove(id);
        Ok(())
    }

    /// Starts a routine outside its schedule. An error may mean that the run
    /// started and its history was not written.
    pub fn run_now(&self, id: &str, runner: &dyn Runner) -> Result<Run, Error> {
        let mut state = self.held();
        let i = state.index(id)?;
        state.start(i, (self.now)(), runner)
    }

    /// Runs what falls due until the token is cancelled. A start in hand is
    /// finished first.
    pub async fn watch(self: Arc<Self>, cancel: CancellationToken, runner: Arc<dyn Runner>) {
        let mut tick = tokio::time::interval(EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                _ = tick.tick() => {}
            }
            let (store, runner) = (self.clone(), runner.clone());
            if let Err(e) = tokio::task::spawn_blocking(move || store.run_due(&*runner)).await {
                gostd::process::warn(format_args!("Run the routines that are due: {e}"));
            }
        }
    }

    /// Moves each due routine on before starting it, so a program that stops in
    /// between does not start it twice.
    pub(crate) fn run_due(&self, runner: &dyn Runner) {
        self.start_due(self.move_on(), runner);
    }

    /// Sets the next run of each due routine and returns the ids of the ones to
    /// start.
    pub(crate) fn move_on(&self) -> Vec<String> {
        let mut state = self.held();
        let now = (self.now)();
        let mut list = state.list.clone();
        let mut due = Vec::new();
        let mut changed = false;
        for r in &mut list {
            if !r.enabled || r.next.is_zero() || r.next > now {
                continue;
            }
            // A zone that no longer loads keeps the routine as it is, and says so
            // once rather than ending its schedule.
            if let Err(e) = r.location() {
                let error = e.to_string();
                if r.runs.first().is_none_or(|run| run.error != error) {
                    r.push(Run {
                        at: now,
                        error,
                        ..Run::default()
                    });
                    changed = true;
                }
                continue;
            }
            changed = true;
            let behind = now.since(r.next) > LATE;
            r.next = r.after(now).unwrap_or_default();
            r.enabled = !r.next.is_zero();
            if r.catch_up || !behind {
                due.push((r.id.clone(), behind));
            }
        }
        if changed && let Err(e) = state.write(list) {
            gostd::process::warn(format_args!("{e}"));
            return Vec::new();
        }
        let ids = due.iter().map(|(id, _)| id.clone()).collect();
        state.pending.extend(due);
        ids
    }

    /// Starts each of the routines that is still pending, as it stands now.
    pub(crate) fn start_due(&self, due: Vec<String>, runner: &dyn Runner) {
        for id in due {
            let mut state = self.held();
            let Ok(i) = state.index(&id) else { continue };
            if state.pending.remove(&id).is_some()
                && let Err(e) = state.start(i, (self.now)(), runner)
            {
                gostd::process::warn(format_args!("{e}"));
            }
        }
    }
}

impl Routine {
    fn push(&mut self, run: Run) {
        self.runs.insert(0, run);
        self.runs.truncate(MAX_RUNS);
    }
}

impl State {
    fn index(&self, id: &str) -> Result<usize, Error> {
        self.list
            .iter()
            .position(|r| r.id == id)
            .ok_or(Error::NotFound)
    }

    /// Runs a routine as it stands, unless the conversation it last started is
    /// still going. The lock is held through the launch, so an edit lands before
    /// or after a run starts and a second start sees the first.
    fn start(&mut self, i: usize, at: Time, runner: &dyn Runner) -> Result<Run, Error> {
        let mut list = self.list.clone();
        let r = &mut list[i];
        let mut run = Run {
            at,
            ..Run::default()
        };
        if self
            .last
            .get(&r.id)
            .is_some_and(|last| runner.running(last))
        {
            run.error = "Skipped: the last run is still going".to_owned();
        } else {
            let (session, error) = runner.run_prompt(&r.project, &r.name, &r.prompt, &r.mode);
            if !session.is_empty() {
                self.last.insert(r.id.clone(), session.clone());
            }
            (run.session, run.error) = (session, error.unwrap_or_default());
        }
        r.push(run.clone());
        self.write(list)?;
        Ok(run)
    }

    /// Saves a list and then holds it.
    fn write(&mut self, list: Vec<Routine>) -> Result<(), Error> {
        let text = gojson::to_string_pretty(&list).or_else(|e| fail(e.to_string()))? + "\n";
        config::write_atomic(&self.path, text.as_bytes(), 0o600)
            .or_else(|e| fail(e.to_string()))?;
        self.list = list;
        Ok(())
    }
}
