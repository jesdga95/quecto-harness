//! The entities and every action on them. An action changes what it can at
//! once, calls the harness, and puts it back if the harness refuses.

use crate::app::AppData;
use crate::artifacts::{Artifact, file_artifact_id};
use crate::dialogs::Reply;
use crate::dock::{DockData, Section};
use crate::files::{FileRef, in_project, written_match};
use crate::notices::{
    Answered, Confirm, ConfirmRequest, FULL_AUTO_EVERYWHERE, Quotes, TOAST_MS, ToastKind, Toasts,
    full_auto_question,
};
use crate::prefs::{Prefs, ThemePref};
use crate::proc::ProcData;
use crate::session::{Effect, Rows, SessionData, add_message};
use client::protocol::{self as p, Effort, PermMode, ProcessStatus, WorkMode};
use client::transcript::{apply_event, outcome_label, push_user};
use client::{
    ApiError, Attached, Client, Git, GitActionReply, GitOp, HarnessEvent as E, PermissionDecision,
    SessionStream, ShellAction, TranscriptItem as Item,
};
use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::Shared;
use gpui::{App, AppContext as _, AsyncApp, Entity, EventEmitter, Global, Task};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Streamed text is gathered for one frame before it is applied.
const FRAME: Duration = Duration::from_millis(16);
const ROUTINE_POLL: Duration = Duration::from_secs(15);
const MODEL_REFRESH: Duration = Duration::from_secs(5);
/// The wait between tries at reading a session whose send went unanswered.
const RECONNECT: Duration = Duration::from_secs(3);

/// Sent by the session entity after a batch of events, or a snapshot.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionChanged {
    /// The log was replaced.
    Reset,
    /// These rows were added, changed or removed.
    Updated(Rows),
    /// The session with this id is gone. It need not be the open one.
    Deleted(String),
}

impl EventEmitter<SessionChanged> for SessionData {}

#[derive(Default)]
pub struct GitData {
    /// None before the first read and with no project.
    pub git: Option<Git>,
    /// Kept while the panel is closed.
    pub message: String,
    read: u64,
}

/// The one subagent run the panel is following.
#[derive(Default)]
pub struct RunsData {
    pub run_id: String,
    pub items: Vec<Item>,
}

#[derive(Default)]
struct Tasks {
    session: Option<Task<()>>,
    run: Option<Task<()>>,
    feed: Option<Task<()>>,
    routines: Option<Task<()>>,
    refreshed: Option<Instant>,
    /// The wait for the model server to say what it holds. A later one ends it.
    reading: Option<Task<()>>,
    /// Runs already seen in routines, so a new one refetches the sessions.
    routine_runs: String,
    /// Bumped when the screen moves to another conversation.
    moves: u64,
    /// Bumped by a project pick and a first message, either of which overrides
    /// the session a project pick has still to open.
    picks: u64,
    /// A first message on its way, which later ones from the same empty screen
    /// wait for, and the count of moves it was sent at.
    opening: Option<(u64, Opening)>,
    /// The project and session to open at start, in place of the newest.
    resume: Option<(String, String)>,
    /// Another store has taken over, so this one draws nothing more.
    replaced: bool,
}

/// Answers the session once its first message has been taken.
type Opening = Shared<oneshot::Receiver<String>>;

#[derive(Clone)]
pub struct Store {
    pub client: Client,
    pub app: Entity<AppData>,
    pub session: Entity<SessionData>,
    pub dock: Entity<DockData>,
    pub git: Entity<GitData>,
    pub procs: Entity<ProcData>,
    pub runs: Entity<RunsData>,
    pub toasts: Entity<Toasts>,
    pub confirm: Entity<Confirm>,
    pub quotes: Entity<Quotes>,
    pub prefs: Entity<Prefs>,
    prefs_path: Option<PathBuf>,
    tasks: Rc<RefCell<Tasks>>,
    /// The client of whichever store has taken over, shared with those before.
    latest: Rc<RefCell<Client>>,
}

impl Global for Store {}

fn now() -> i64 {
    client::clock::now_ms()
}

/// A whole session is large, so it is parsed off the main thread.
async fn read_session(
    client: &Client,
    id: &str,
    cx: &AsyncApp,
) -> Result<client::Transcript, ApiError> {
    let (client, id) = (client.clone(), id.to_owned());
    cx.background_spawn(async move { client.get_session(&id).await })
        .await
}

/// The stream's next event, read off the main thread since a resync parses a
/// whole session.
async fn next_event(mut stream: SessionStream, cx: &AsyncApp) -> (Option<E>, SessionStream) {
    cx.background_spawn(async move { (stream.next().await, stream) })
        .await
}

/// `first` and whatever has arrived since, decoded off the main thread.
async fn drain(mut stream: SessionStream, first: E, cx: &AsyncApp) -> (Vec<E>, SessionStream) {
    cx.background_spawn(async move {
        let mut batch = vec![first];
        while let Some(more) = stream.try_next() {
            batch.push(more);
        }
        (batch, stream)
    })
    .await
}

/// How often the log holds this message, sent or queued.
fn held(items: &[Item], queued: &[client::Steer], message: &str, files: usize) -> usize {
    // A queued message joins the others waiting with it.
    let same = |text: &str, count: usize, joined: bool| {
        if message.is_empty() {
            text.is_empty() && count == files
        } else {
            text == message || (joined && text.contains(message))
        }
    };
    let sent = items.iter().filter(|i| match i {
        Item::User(u) => same(&u.text, u.files.len(), u.steer),
        _ => false,
    });
    let waiting = queued.iter().filter(|q| same(&q.text, q.files.len(), true));
    sent.count() + waiting.count()
}

fn streaming(e: &E) -> bool {
    matches!(
        e,
        E::Delta { .. } | E::Reasoning { .. } | E::ToolArgs { .. } | E::ProcOutput { .. }
    )
}

impl Store {
    /// `prefs_path` None keeps preferences in memory.
    pub fn new(client: Client, prefs_path: Option<PathBuf>, cx: &mut App) -> Store {
        let prefs = prefs_path.as_deref().map(Prefs::load).unwrap_or_default();
        Store {
            latest: Rc::new(RefCell::new(client.clone())),
            client,
            app: cx.new(|_| AppData::default()),
            session: cx.new(|_| SessionData::default()),
            dock: cx.new(|_| DockData::default()),
            git: cx.new(|_| GitData::default()),
            procs: cx.new(|_| ProcData::default()),
            runs: cx.new(|_| RunsData::default()),
            toasts: cx.new(|_| Toasts::default()),
            confirm: cx.new(|_| Confirm::default()),
            quotes: cx.new(|_| Quotes::default()),
            prefs: cx.new(|_| prefs),
            prefs_path,
            tasks: Rc::default(),
        }
    }

    /// Where unsent messages are kept, beside the preferences.
    pub fn drafts_path(&self) -> Option<PathBuf> {
        let path = self.prefs_path.as_deref()?;
        Some(path.with_file_name("drafts.json"))
    }

    /// Runs `work` on the foreground with a handle on the store.
    pub(crate) fn spawn<F>(&self, cx: &mut App, work: impl FnOnce(Store, AsyncApp) -> F + 'static)
    where
        F: Future<Output = ()> + 'static,
    {
        let store = self.clone();
        cx.spawn(async move |cx| work(store, cx.clone()).await)
            .detach();
    }

    /// Changes the open session and tells the screens which rows moved.
    fn change_session<R>(&self, cx: &mut App, change: impl FnOnce(&mut SessionData) -> R) -> R {
        self.session.update(cx, |s, cx| {
            let out = change(s);
            let rows = std::mem::take(&mut s.rows);
            if !rows.is_empty() {
                cx.emit(SessionChanged::Updated(rows));
            }
            cx.notify();
            out
        })
    }

    pub(crate) fn edit<T: 'static>(entity: &Entity<T>, cx: &mut App, change: impl FnOnce(&mut T)) {
        entity.update(cx, |data, cx| {
            change(data);
            cx.notify();
        });
    }

    pub fn toast(&self, text: &str, kind: ToastKind, sticky: bool, cx: &mut App) {
        let id = self.toasts.update(cx, |t, cx| {
            cx.notify();
            t.push(text, kind, sticky)
        });
        if let Some(id) = id.filter(|_| !sticky) {
            self.spawn(cx, move |store, cx| async move {
                cx.background_executor()
                    .timer(Duration::from_millis(TOAST_MS))
                    .await;
                cx.update(|cx| store.dismiss_toast(id, cx));
            });
        }
    }

    pub fn dismiss_toast(&self, id: u64, cx: &mut App) {
        Self::edit(&self.toasts, cx, |t| t.dismiss(id));
    }

    fn fail(&self, err: &ApiError, cx: &mut App) {
        // Its toasts would land on the screen that replaced it, for good.
        if self.tasks.borrow().replaced {
            return;
        }
        Self::edit(&self.app, cx, |a| a.error.clone_from(&err.message));
        if err.status == 401 {
            return self.toast(&err.message, ToastKind::Connection, true, cx);
        }
        self.toast(&err.message, ToastKind::Error, false, cx);
        Self::edit(&self.session, cx, |s| s.status = client::TurnStatus::Idle);
    }

    /// Reports a failure once, in the bar at the top of the page.
    pub(crate) fn guard<T>(&self, result: Result<T, ApiError>, cx: &mut App) -> Option<T> {
        match result {
            Ok(value) => {
                if !self.app.read(cx).error.is_empty() {
                    Self::edit(&self.app, cx, |a| a.error.clear());
                }
                Some(value)
            }
            Err(err) => {
                self.fail(&err, cx);
                None
            }
        }
    }

    pub fn ask(&self, request: ConfirmRequest, cx: &mut App) -> oneshot::Receiver<Answered> {
        self.confirm.update(cx, |c, cx| {
            cx.notify();
            c.ask(request)
        })
    }

    pub fn answer_confirm(&self, choice: Answered, cx: &mut App) {
        Self::edit(&self.confirm, cx, |c| c.answer(choice));
    }

    // Preferences.

    fn change_prefs(&self, cx: &mut App, change: impl FnOnce(&mut Prefs)) {
        Self::edit(&self.prefs, cx, change);
        if let Some(path) = &self.prefs_path
            && let Err(e) = self.prefs.read(cx).save(path)
        {
            let text = format!("Save the preferences: {e}");
            self.toast(&text, ToastKind::Warn, false, cx);
        }
    }

    pub fn set_theme(&self, theme: ThemePref, cx: &mut App) {
        self.change_prefs(cx, |p| p.theme = theme);
    }

    pub fn toggle_folded(&self, path: &str, cx: &mut App) {
        self.change_prefs(cx, |p| {
            if !p.folded_projects.remove(path) {
                p.folded_projects.insert(path.to_owned());
            }
        });
    }

    pub fn toggle_expanded(&self, path: &str, cx: &mut App) {
        self.change_prefs(cx, |p| {
            if !p.expanded_projects.remove(path) {
                p.expanded_projects.insert(path.to_owned());
            }
        });
    }

    // Startup and the catalog.

    pub async fn refresh_state(&self, cx: &mut AsyncApp) -> bool {
        let got = self.client.get_held_state().await;
        cx.update(|cx| {
            let Some(state) = self.guard(got, cx) else {
                return false;
            };
            Self::edit(&self.app, cx, |a| a.take_state(state));
            self.sync_work_mode(cx);
            self.read_model_server(cx);
            true
        })
    }

    /// Quiet: a harness that does not answer is reported by its streams.
    fn read_model_server(&self, cx: &mut App) {
        Self::edit(&self.app, cx, |a| a.asking = true);
        let store = self.clone();
        let reading = cx.spawn(async move |cx| {
            let got = store.client.get_state().await;
            cx.update(|cx| {
                Self::edit(&store.app, cx, |a| {
                    a.asking = false;
                    if let Ok(state) = got {
                        a.take_reading(state);
                    }
                });
            });
        });
        self.tasks.borrow_mut().reading = Some(reading);
    }

    pub fn init(&self, cx: &mut App) {
        self.spawn(cx, |store, mut cx| async move {
            if !store.refresh_state(&mut cx).await {
                return;
            }
            store.load_sessions(&mut cx).await;
            cx.update(|cx| {
                store.watch_feed(cx);
                store.poll_routines(cx);
                Self::edit(&store.app, cx, |a| a.ready = true);
                store.open_at_start(cx);
            });
        });
    }

    fn open_at_start(&self, cx: &mut App) {
        let resume = self.tasks.borrow_mut().resume.take();
        let app = self.app.read(cx);
        let known = |path: &str| app.projects.iter().any(|p| p.path == path);
        if let Some((project, session)) = resume.filter(|(project, _)| known(project)) {
            let held = app.sessions_of(&project).iter().any(|s| s.id == session);
            self.select_project(&project, false, cx);
            if held {
                self.select_session(&session, cx);
            }
        } else if let Some(first) = app.projects.first().map(|p| p.path.clone()) {
            self.select_project(&first, true, cx);
        }
    }

    /// Takes over from a store being replaced: opens what it had open and ends
    /// its streams and polls. Call before `init`.
    pub fn replace(&mut self, old: &Store, cx: &App) {
        *old.latest.borrow_mut() = self.client.clone();
        self.latest = old.latest.clone();
        let project = old.app.read(cx).project_path.clone();
        let session = old.session.read(cx).id.clone();
        let open = (!project.is_empty()).then_some((project, session));
        // One that never got as far as opening anything passes on what it was given.
        let resume = old.tasks.borrow_mut().resume.take().or(open);
        self.tasks.borrow_mut().resume = resume;
        let ended = std::mem::take(&mut *old.tasks.borrow_mut());
        old.tasks.borrow_mut().replaced = true;
        drop(ended);
    }

    fn watch_feed(&self, cx: &mut App) {
        let store = self.clone();
        let mut feed = self.client.watch_sessions();
        self.tasks.borrow_mut().feed = Some(cx.spawn(async move |cx| {
            while let Some(got) = feed.next().await {
                cx.update(|cx| {
                    let open = store.session.read(cx).id.clone();
                    Self::edit(&store.app, cx, |a| {
                        a.take_feed(got.sessions, got.whole, &open)
                    });
                });
            }
        }));
    }

    fn poll_routines(&self, cx: &mut App) {
        let store = self.clone();
        self.tasks.borrow_mut().routines = Some(cx.spawn(async move |cx| {
            loop {
                store.load_routines(cx).await;
                cx.background_executor().timer(ROUTINE_POLL).await;
            }
        }));
    }

    pub async fn load_sessions(&self, cx: &mut AsyncApp) {
        let projects = cx.update(|cx| self.app.read(cx).projects.clone());
        let lists = futures::future::try_join_all(
            projects.iter().map(|p| self.client.list_sessions(&p.path)),
        )
        .await;
        cx.update(|cx| {
            if let Some(lists) = self.guard(lists, cx) {
                Self::edit(&self.app, cx, |a| {
                    a.sessions = projects.iter().map(|p| p.path.clone()).zip(lists).collect()
                });
            }
        });
    }

    pub fn reload_sessions(&self, cx: &mut App) {
        self.spawn(cx, |store, mut cx| async move {
            store.load_sessions(&mut cx).await
        });
    }

    /// Quiet: a failure leaves the list as it was.
    pub async fn load_routines(&self, cx: &mut AsyncApp) {
        let Ok(list) = self.client.list_routines().await else {
            return;
        };
        let runs: Vec<String> = list
            .iter()
            .flat_map(|r| r.runs.iter().map(|run| run.session.clone()))
            .collect();
        let runs = runs.join(",");
        let new = cx.update(|cx| {
            Self::edit(&self.app, cx, |a| a.routines = list);
            let mut tasks = self.tasks.borrow_mut();
            let new = tasks.routine_runs != runs;
            tasks.routine_runs = runs;
            new
        });
        if new {
            self.load_sessions(cx).await;
        }
    }

    // Projects and sessions.

    pub fn select_project(&self, path: &str, open_first: bool, cx: &mut App) {
        let path = path.to_owned();
        Self::edit(&self.app, cx, |a| a.project_path.clone_from(&path));
        let asked = {
            let mut tasks = self.tasks.borrow_mut();
            tasks.picks += 1;
            (tasks.moves, tasks.picks)
        };
        self.spawn(cx, move |store, cx| async move {
            let allow = store.client.list_allowlist(&path).await;
            cx.update(|cx| {
                let allow = store.guard(allow, cx).unwrap_or_default();
                if store.app.read(cx).project_path == path {
                    Self::edit(&store.app, cx, |a| a.allowlist = allow);
                }
                // What the user chose meanwhile stays on screen.
                let now = {
                    let tasks = store.tasks.borrow();
                    (tasks.moves, tasks.picks)
                };
                if now != asked {
                    return;
                }
                let first = store
                    .app
                    .read(cx)
                    .sessions_of(&path)
                    .first()
                    .map(|s| s.id.clone());
                match first.filter(|_| open_first) {
                    Some(id) => store.select_session(&id, cx),
                    None => store.clear_session(cx),
                }
            });
        });
    }

    /// Empties the screen, leaving the project.
    pub fn clear_session(&self, cx: &mut App) {
        self.moved();
        Self::edit(&self.session, cx, SessionData::clear);
        self.session
            .update(cx, |_, cx| cx.emit(SessionChanged::Reset));
        Self::edit(&self.procs, cx, |p| *p = ProcData::default());
        self.close_panel(cx);
        self.load_git(cx);
        Self::edit(&self.dock, cx, DockData::reset);
        if !self.app.read(cx).connected {
            self.connection_back(cx);
        }
    }

    pub fn new_session(&self, cx: &mut App) {
        self.clear_session(cx);
    }

    pub fn select_session(&self, id: &str, cx: &mut App) {
        let id = id.to_owned();
        self.moved();
        Self::edit(&self.session, cx, |s| s.id.clone_from(&id));
        self.spawn(cx, move |store, cx| async move {
            let got = read_session(&store.client, &id, &cx).await;
            let Some(t) = cx.update(|cx| store.guard(got, cx)) else {
                return;
            };
            // A session from another project's list makes that project current.
            let project = t.session.project.clone();
            let moved =
                cx.update(|cx| !project.is_empty() && project != store.app.read(cx).project_path);
            if moved {
                cx.update(|cx| Self::edit(&store.app, cx, |a| a.project_path.clone_from(&project)));
                let allow = store.client.list_allowlist(&project).await;
                cx.update(|cx| {
                    let allow = store.guard(allow, cx).unwrap_or_default();
                    Self::edit(&store.app, cx, |a| a.allowlist = allow);
                });
            }
            cx.update(|cx| {
                if store.session.read(cx).id != id {
                    return;
                }
                let keep_git = {
                    let d = store.dock.read(cx);
                    d.panel && d.section == Section::Git
                };
                store.close_runs(cx);
                Self::edit(&store.session, cx, |s| s.open(t, now()));
                store
                    .session
                    .update(cx, |_, cx| cx.emit(SessionChanged::Reset));
                Self::edit(&store.procs, cx, |p| *p = ProcData::default());
                Self::edit(&store.dock, cx, |d| {
                    d.reset();
                    if keep_git {
                        d.show_section(Section::Git);
                    } else {
                        d.panel = false;
                    }
                });
                store.mark_announced(cx);
                Self::edit(&store.app, cx, |a| {
                    a.finished.remove(&id);
                });
                store.follow(&id, cx);
                store.load_git(cx);
                store.load_processes(cx);
            });
        });
    }

    /// Drops what belongs to the conversation being left.
    fn moved(&self) {
        let mut tasks = self.tasks.borrow_mut();
        tasks.session = None;
        tasks.moves += 1;
    }

    /// Follows the open session's stream, applying what has arrived once a frame.
    fn follow(&self, id: &str, cx: &mut App) {
        let store = self.clone();
        let mut stream = self.client.events(id);
        let task = cx.spawn(async move |cx| {
            loop {
                let (first, back) = next_event(stream, cx).await;
                stream = back;
                let Some(first) = first else { break };
                if streaming(&first) {
                    cx.background_executor().timer(FRAME).await;
                }
                let (batch, back) = drain(stream, first, cx).await;
                stream = back;
                cx.update(|cx| store.apply(batch, cx));
            }
        });
        self.tasks.borrow_mut().session = Some(task);
    }

    /// Applies a batch of stream events and notifies once.
    pub fn apply(&self, batch: Vec<E>, cx: &mut App) {
        let (effects, reset) = self.session.update(cx, |s, cx| {
            let mut effects = Vec::new();
            for event in batch {
                for e in s.apply(event, now()) {
                    if !effects.contains(&e) || matches!(e, Effect::Proc(_)) {
                        effects.push(e);
                    }
                }
            }
            let reset = effects.contains(&Effect::Resynced);
            cx.emit(if reset {
                s.rows = Rows::default();
                SessionChanged::Reset
            } else {
                SessionChanged::Updated(std::mem::take(&mut s.rows))
            });
            cx.notify();
            (effects, reset)
        });
        if reset {
            self.mark_announced(cx);
        }
        for effect in effects {
            self.run_effect(effect, cx);
        }
    }

    fn run_effect(&self, effect: Effect, cx: &mut App) {
        match effect {
            Effect::LoadGit => self.load_git(cx),
            Effect::LoadSessions => self.reload_sessions(cx),
            Effect::RefreshModels { settled } => self.refresh_models(settled, cx),
            Effect::Announce => self.announce(cx),
            Effect::AnnounceOpened => self.announce_opened(cx),
            Effect::TurnStarted => Self::edit(&self.dock, cx, |d| d.dismissed = false),
            Effect::PlanAppeared => Self::edit(&self.dock, cx, |d| {
                if !d.pinned {
                    d.section = Section::Plan;
                }
                if !d.dismissed {
                    d.panel = true;
                }
            }),
            Effect::Written(path) => {
                let path = in_project(&path, &self.app.read(cx).project_path);
                let cached = self.dock.read(cx).files.contains_key(&path);
                if !path.is_empty() && (cached || self.artifacts(cx).iter().any(|a| a.path == path))
                {
                    self.load_file(&path, false, cx);
                }
            }
            Effect::ConnectionLost(message) => {
                let text =
                    message.unwrap_or_else(|| "The harness is not reachable, reconnecting".into());
                Self::edit(&self.app, cx, |a| {
                    a.connected = false;
                    a.error.clone_from(&text);
                });
                self.toast(&text, ToastKind::Connection, true, cx);
            }
            Effect::ConnectionBack => self.connection_back(cx),
            Effect::Proc(event) => Self::edit(&self.procs, cx, |p| p.apply(event)),
            Effect::Resynced => {}
        }
    }

    fn connection_back(&self, cx: &mut App) {
        Self::edit(&self.app, cx, |a| {
            a.connected = true;
            a.error.clear();
        });
        Self::edit(&self.toasts, cx, Toasts::dismiss_connection);
    }

    /// The model list changes at most once a turn, when a load finishes.
    fn refresh_models(&self, settled: bool, cx: &mut App) {
        {
            let mut tasks = self.tasks.borrow_mut();
            if !settled
                && tasks
                    .refreshed
                    .is_some_and(|at| at.elapsed() < MODEL_REFRESH)
            {
                return;
            }
            tasks.refreshed = Some(Instant::now());
        }
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.list_models(settled).await;
            cx.update(|cx| {
                if let Some(models) = store.guard(got, cx) {
                    Self::edit(&store.app, cx, |a| a.models = models);
                }
            });
        });
    }

    pub fn pick_and_add_project(&self, cx: &mut App) {
        self.spawn(cx, |store, cx| async move {
            let got = store.client.pick_directory().await;
            if let Some(Some(path)) = cx.update(|cx| store.guard(got, cx)) {
                cx.update(|cx| store.add_project(path, cx));
            }
        });
    }

    pub fn add_project(&self, path: String, cx: &mut App) {
        self.spawn(cx, move |store, mut cx| async move {
            let known: Vec<String> = cx.update(|cx| {
                store
                    .app
                    .read(cx)
                    .projects
                    .iter()
                    .map(|p| p.path.clone())
                    .collect()
            });
            let got = store.client.add_project(&path).await;
            let Some(projects) = cx.update(|cx| store.guard(got, cx)) else {
                return;
            };
            // The server cleans the path it stores, so the new entry is selected.
            let added = projects
                .iter()
                .find(|p| !known.contains(&p.path))
                .map(|p| p.path.clone());
            cx.update(|cx| Self::edit(&store.app, cx, |a| a.projects = projects));
            store.load_sessions(&mut cx).await;
            cx.update(|cx| store.select_project(&added.unwrap_or(path), true, cx));
        });
    }

    pub fn remove_project(&self, path: String, cx: &mut App) {
        self.spawn(cx, move |store, mut cx| async move {
            let got = store.client.remove_project(&path).await;
            let Some(projects) = cx.update(|cx| store.guard(got, cx)) else {
                return;
            };
            cx.update(|cx| {
                let next = projects.first().map(|p| p.path.clone());
                let was_open = store.app.read(cx).project_path == path;
                Self::edit(&store.app, cx, |a| a.projects = projects);
                if was_open {
                    store.clear_session(cx);
                    match next {
                        Some(next) => store.select_project(&next, true, cx),
                        None => Self::edit(&store.app, cx, |a| a.project_path.clear()),
                    }
                }
            });
            store.load_sessions(&mut cx).await;
        });
    }

    /// Puts projects in a new order, and back if the harness refuses.
    pub fn reorder_projects(&self, paths: Vec<String>, cx: &mut App) {
        let before = self.app.read(cx).projects.clone();
        let ordered: Vec<_> = paths
            .iter()
            .filter_map(|p| before.iter().find(|have| &have.path == p).cloned())
            .collect();
        Self::edit(&self.app, cx, |a| a.projects = ordered);
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.reorder_projects(paths).await;
            cx.update(|cx| {
                let projects = store.guard(got, cx).unwrap_or(before);
                Self::edit(&store.app, cx, |a| a.projects = projects);
            });
        });
    }

    pub fn delete_session(&self, id: String, cx: &mut App) {
        self.spawn(cx, move |store, mut cx| async move {
            let got = store.client.delete_session(&id).await;
            if cx.update(|cx| store.guard(got, cx)).is_none() {
                return;
            }
            let was_open = cx.update(|cx| store.session.read(cx).id == id);
            if was_open {
                cx.update(|cx| store.clear_session(cx));
            }
            cx.update(|cx| {
                let gone = SessionChanged::Deleted(id);
                store.session.update(cx, |_, cx| cx.emit(gone));
            });
            store.load_sessions(&mut cx).await;
            if was_open {
                cx.update(|cx| {
                    let app = store.app.read(cx);
                    if let Some(next) = app
                        .sessions_of(&app.project_path)
                        .first()
                        .map(|s| s.id.clone())
                    {
                        store.select_session(&next, cx);
                    }
                });
            }
        });
    }

    // Messages.

    /// Sends a message, creating the session on the empty screen. While a turn
    /// runs it is queued. An error means the harness does not have the message,
    /// so it can be given back to the reader.
    pub fn send(&self, text: String, files: Vec<String>, cx: &mut App) -> Reply<()> {
        let message = text.trim().to_owned();
        if message.is_empty() && files.is_empty() {
            return self.reply(cx, |_, _| async { Ok(()) });
        }
        let moves = self.tasks.borrow().moves;
        let open = self.session.read(cx).id.clone();
        let waiting = self.tasks.borrow().opening.clone();
        if let Some((_, first)) = waiting.filter(|w| w.0 == moves) {
            return self.reply(cx, move |store, mut cx| async move {
                // A first message that made no session leaves this one to.
                match first.await {
                    Ok(id) => store.send_to(id, message, files, &mut cx).await,
                    Err(_) => {
                        let again = cx.update(|cx| store.send(message, files, cx));
                        again.await.unwrap_or(Ok(()))
                    }
                }
            });
        }
        if !open.is_empty() {
            return self.reply(cx, move |store, mut cx| async move {
                store.send_to(open, message, files, &mut cx).await
            });
        }
        let project = {
            let a = self.app.read(cx);
            a.config.as_ref().map(|_| a.project_path.clone())
        };
        let Some(project) = project.filter(|p| !p.is_empty()) else {
            return self.reply(cx, |_, _| async { Err("No project is open".to_owned()) });
        };
        let (made, first) = oneshot::channel();
        {
            let mut tasks = self.tasks.borrow_mut();
            tasks.picks += 1;
            tasks.opening = Some((moves, first.shared()));
        }
        self.reply(cx, move |store, mut cx| async move {
            let done = |store: &Store| {
                let mut tasks = store.tasks.borrow_mut();
                if tasks.opening.as_ref().is_some_and(|o| o.0 == moves) {
                    tasks.opening = None;
                }
            };
            let got = store.client.create_session(&project).await;
            let session = match store.report(got, &mut cx) {
                Ok(session) => session,
                Err(error) => {
                    done(&store);
                    return Err(error);
                }
            };
            // A screen that moved on meanwhile is left where it is.
            cx.update(|cx| {
                if store.tasks.borrow().moves == moves {
                    Self::edit(&store.session, cx, |s| s.id.clone_from(&session.id));
                    store.follow(&session.id, cx);
                }
            });
            let sent = store
                .send_to(session.id.clone(), message, files, &mut cx)
                .await;
            done(&store);
            let _ = made.send(session.id);
            sent
        })
    }

    /// Draws the message only when its session is the one on screen.
    async fn send_to(
        &self,
        id: String,
        message: String,
        files: Vec<String>,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let count = files.len();
        let (open, idle, seen, before) = cx.update(|cx| {
            let s = self.session.read(cx);
            let open = s.id == id;
            let before = if open {
                held(&s.items, &s.steers, &message, count)
            } else {
                0
            };
            (
                open,
                s.status == client::TurnStatus::Idle,
                s.queue_events,
                before,
            )
        });
        if !open {
            let got = self
                .client
                .send_message(&id, &message, files, None, None)
                .await;
            if let Err(e) = got {
                self.unsettled(&id, &message, count, before, e, cx).await?;
            }
            self.load_sessions(cx).await;
            return Ok(());
        }
        let same_queue = |cx: &App| {
            let s = self.session.read(cx);
            s.id == id && s.queue_events == seen
        };
        if !idle {
            let got = self
                .client
                .send_message(&id, &message, files, None, None)
                .await;
            return match got {
                Ok(sent) => {
                    cx.update(|cx| {
                        self.guard(Ok(()), cx);
                        if same_queue(cx) {
                            Self::edit(&self.session, cx, |s| s.steers = sent.steers);
                        }
                    });
                    Ok(())
                }
                Err(e) => self.unsettled(&id, &message, count, before, e, cx).await,
            };
        }
        // The bubble is drawn now and taken back if the message is refused.
        let (drawn, mode, effort) = cx.update(|cx| {
            self.change_session(cx, |s| {
                let mut drawn = Vec::new();
                if let Some(divider) = s.mode_change() {
                    drawn.push(divider.id().to_owned());
                    s.push(divider);
                }
                let attached = files
                    .iter()
                    .map(|path| Attached {
                        path: path.clone(),
                        kind: if crate::attachments::looks_like_image(path) {
                            p::AttachmentKind::Image
                        } else {
                            p::AttachmentKind::Text
                        },
                        bytes: 0,
                        file: None,
                        content: None,
                        refused: None,
                    })
                    .collect();
                let len = s.items.len();
                push_user(
                    &mut s.items,
                    message.clone(),
                    attached,
                    0,
                    String::new(),
                    false,
                );
                s.note_added(len);
                drawn.extend(s.items.last().map(|i| i.id().to_owned()));
                s.start_wait(now());
                (drawn, s.work_mode.clone(), s.effort.clone())
            })
        });
        let got = self
            .client
            .send_message(&id, &message, files, Some(mode), Some(effort))
            .await;
        let sent = match got {
            Ok(sent) => sent,
            Err(e) => {
                let settled = self.unsettled(&id, &message, count, before, e, cx).await;
                if settled.is_err() {
                    cx.update(|cx| {
                        self.change_session(cx, |s| {
                            s.remove(&drawn);
                            s.awaiting_model &= s.status != client::TurnStatus::Idle;
                        });
                    });
                    // A refused first message leaves its session, which the list shows.
                    self.load_sessions(cx).await;
                }
                return settled;
            }
        };
        cx.update(|cx| {
            self.guard(Ok(()), cx);
            let same = same_queue(cx);
            let here = self.session.read(cx).id == id;
            self.change_session(cx, |s| {
                if !sent.queued {
                    if let Some(bubble) = drawn.last().filter(|_| here) {
                        s.update(bubble, |item| {
                            if let Item::User(u) = item {
                                u.seq = sent.seq;
                                if !sent.files.is_empty() {
                                    u.files.clone_from(&sent.files);
                                }
                            }
                        });
                    }
                } else {
                    s.remove(&drawn);
                    if same {
                        s.steers.clone_from(&sent.steers);
                    }
                }
            });
        });
        if !sent.queued {
            self.load_sessions(cx).await;
        }
        Ok(())
    }

    /// Settles a send that failed. A request the harness answered with a refusal,
    /// or never got, is an error. Otherwise the session says whether it has the
    /// message, asked until it can be read, and is redrawn from that answer.
    async fn unsettled(
        &self,
        id: &str,
        message: &str,
        files: usize,
        before: usize,
        error: ApiError,
        cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let refused = error.unsent || (400..500).contains(&error.status);
        if !refused {
            loop {
                // The server may have come back at another address.
                let client = self.latest.borrow().clone();
                match read_session(&client, id, cx).await {
                    Ok(t) => {
                        let has = held(&t.items, &t.steers, message, files) > before;
                        if !self.tasks.borrow().replaced {
                            cx.update(|cx| self.redraw(t, cx));
                        }
                        if has {
                            return Ok(());
                        }
                        break;
                    }
                    Err(e) if (400..500).contains(&e.status) => break,
                    Err(_) => cx.background_executor().timer(RECONNECT).await,
                }
            }
        }
        let text = error.message.clone();
        cx.update(|cx| self.fail(&error, cx));
        Err(text)
    }

    /// Draws a session just read over the same one on screen, and follows it from
    /// there.
    fn redraw(&self, t: client::Transcript, cx: &mut App) {
        let id = t.session.id.clone();
        if self.session.read(cx).id != id {
            return;
        }
        Self::edit(&self.session, cx, |s| s.open(t, now()));
        self.session
            .update(cx, |_, cx| cx.emit(SessionChanged::Reset));
        self.mark_announced(cx);
        self.follow(&id, cx);
    }

    /// Sends the last message again, asking first when its reply ran tools.
    pub fn resend(&self, seq: i64, text: Option<String>, cx: &mut App) {
        let id = self.session.read(cx).id.clone();
        if id.is_empty() {
            return;
        }
        let calls = self.session.read(cx).tail_tool_calls();
        let ask = (calls > 0).then(|| {
            let call = if calls == 1 { "call" } else { "calls" };
            self.ask(
                ConfirmRequest {
                    title: if text.is_none() { "Run the turn again?" } else { "Send the edited message?" }.into(),
                    body: format!(
                        "The reply to it is removed and the model answers again. That reply made {calls} tool {call}, and what they wrote to disk stays as it is."
                    ),
                    confirm_label: if text.is_none() { "Run again" } else { "Send" }.into(),
                    destructive: true,
                    alternate_label: None,
                },
                cx,
            )
        });
        self.spawn(cx, move |store, mut cx| async move {
            if let Some(answer) = ask
                && answer.await != Ok(Answered::Confirm)
            {
                return;
            }
            let got = store.client.resend(&id, seq, text).await;
            if cx.update(|cx| store.guard(got, cx)).is_some() {
                store.load_sessions(&mut cx).await;
            }
        });
    }

    /// Runs a call against the open session and reports a failure.
    fn on_session<T: 'static, F>(
        &self,
        cx: &mut App,
        call: impl FnOnce(Client, String) -> F + 'static,
        then: impl FnOnce(&Store, T, &mut App) + 'static,
    ) where
        F: Future<Output = Result<T, ApiError>> + 'static,
    {
        let id = self.session.read(cx).id.clone();
        if id.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let got = call(store.client.clone(), id).await;
            cx.update(|cx| {
                if let Some(value) = store.guard(got, cx) {
                    then(&store, value, cx);
                }
            });
        });
    }

    pub fn stop(&self, cx: &mut App) {
        self.on_session(cx, |c, id| async move { c.stop(&id).await }, |_, (), _| {});
    }

    pub fn compact(&self, cx: &mut App) {
        self.on_session(
            cx,
            |c, id| async move { c.compact(&id).await },
            |_, (), _| {},
        );
    }

    pub fn answer_now(&self, cx: &mut App) {
        if !self.session.read(cx).answer_now {
            return;
        }
        Self::edit(&self.session, cx, |s| s.answer_now = false);
        self.on_session(
            cx,
            |c, id| async move { c.answer_now(&id).await },
            |_, _, _| {},
        );
    }

    pub fn edit_steer(&self, id: &str, cx: &mut App) {
        Self::edit(&self.session, cx, |s| {
            if s.editing != id {
                id.clone_into(&mut s.editing);
                let held = s.steers.iter().find(|q| q.id == id);
                s.edit_text = held.map(|q| q.text.clone()).unwrap_or_default();
            }
        });
    }

    /// Keeps the rewording as it is typed, without redrawing for it.
    pub fn set_edit_text(&self, text: String, cx: &mut App) {
        self.session.update(cx, |s, _| s.edit_text = text);
    }

    pub fn cancel_steer_edit(&self, cx: &mut App) {
        Self::edit(&self.session, cx, |s| {
            s.editing.clear();
            s.edit_text.clear();
        });
    }

    /// A message the turn picked up while being reworded is sent as a new one.
    /// An error means the harness does not have the new wording.
    pub fn save_steer_edit(&self, text: String, cx: &mut App) -> Reply<()> {
        let steer = self.session.read(cx).editing.clone();
        let id = self.session.read(cx).id.clone();
        let message = text.trim().to_owned();
        self.reply(cx, move |store, mut cx| async move {
            if steer.is_empty() || message.is_empty() || id.is_empty() {
                return Ok(());
            }
            let got = store.client.edit_steer(&id, &steer, &message).await;
            if store.report(got, &mut cx)? {
                cx.update(|cx| store.cancel_steer_edit(cx));
                return Ok(());
            }
            let again = cx.update(|cx| {
                store.cancel_steer_edit(cx);
                store.send(message, Vec::new(), cx)
            });
            again.await.unwrap_or(Ok(()))
        })
    }

    pub fn delete_steer(&self, steer: String, cx: &mut App) {
        self.on_session(
            cx,
            |c, id| async move { c.delete_steer(&id, &steer).await },
            |store, notice, cx| {
                if let Some(notice) = notice.filter(|n| !n.is_empty()) {
                    store.toast(&notice, ToastKind::Warn, true, cx);
                }
            },
        );
    }

    pub fn send_steer_now(&self, steer: String, cx: &mut App) {
        self.on_session(
            cx,
            |c, id| async move { c.send_steer_now(&id, &steer).await },
            |_, _, _| {},
        );
    }

    /// The outcome is written before the answer goes out, so a card is answered once.
    pub fn decide(&self, card: String, decision: PermissionDecision, cx: &mut App) {
        let label = outcome_label(&decision);
        let set = |store: &Store, outcome: Option<String>, cx: &mut App| {
            store.change_session(cx, |s| {
                s.update(&card, |item| {
                    if let Item::Permission(c) = item {
                        c.outcome = outcome;
                    }
                });
            });
        };
        let open = self
            .session
            .read(cx)
            .open_permissions()
            .any(|p| p.id == card);
        if !open {
            return;
        }
        set(self, Some(label), cx);
        let card = card.clone();
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.decide(&card, &decision).await;
            if let Err(e) = &got {
                cx.update(|cx| {
                    store.change_session(cx, |s| {
                        s.update(&card, |item| {
                            if let Item::Permission(c) = item {
                                c.outcome = None;
                            }
                        });
                    });
                    store.fail(e, cx);
                });
                return;
            }
            cx.update(|cx| store.guard(got, cx));
            if matches!(decision, PermissionDecision::Always { .. }) {
                let project = cx.update(|cx| store.app.read(cx).project_path.clone());
                let got = store.client.list_allowlist(&project).await;
                cx.update(|cx| {
                    if let Some(list) = store.guard(got, cx) {
                        Self::edit(&store.app, cx, |a| a.allowlist = list);
                    }
                });
            }
        });
    }

    /// The card closes on the click and reopens if the answer is refused.
    pub fn answer(&self, call: String, answer: p::Answer, cx: &mut App) {
        let take = self.change_session(cx, |s| {
            s.update(&call, |item| match item {
                Item::Tool(t) => t.ask_id.take(),
                _ => None,
            })
            .flatten()
        });
        let Some(ask) = take else { return };
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.answer(&ask, &answer).await;
            cx.update(|cx| {
                if store.guard(got, cx).is_none() {
                    store.change_session(cx, |s| {
                        s.update(&call, |item| {
                            if let Item::Tool(t) = item {
                                t.ask_id = Some(ask);
                            }
                        });
                    });
                }
            });
        });
    }

    pub fn remove_allowed(&self, prefix: String, cx: &mut App) {
        let project = self.app.read(cx).project_path.clone();
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.remove_allowed(&project, &prefix).await;
            cx.update(|cx| {
                if let Some(list) = store.guard(got, cx) {
                    Self::edit(&store.app, cx, |a| a.allowlist = list);
                }
            });
        });
    }

    // Settings that apply as they are picked.

    /// A plan choice the toolset cannot offer goes back to execute.
    pub(crate) fn sync_work_mode(&self, cx: &mut App) {
        let s = self.session.read(cx);
        if s.work_mode == WorkMode::Plan
            && !self.app.read(cx).offers_plan(s.toolset.as_ref(), &s.tools)
        {
            Self::edit(&self.session, cx, |s| s.work_mode = WorkMode::Execute);
        }
    }

    pub fn set_work_mode(&self, mode: WorkMode, cx: &mut App) {
        let s = self.session.read(cx);
        if mode == WorkMode::Plan && !self.app.read(cx).offers_plan(s.toolset.as_ref(), &s.tools) {
            return self.toast("Plan mode needs the plan tools", ToastKind::Info, false, cx);
        }
        let (before, id) = (s.work_mode.clone(), s.id.clone());
        Self::edit(&self.session, cx, |s| s.work_mode = mode.clone());
        if id.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.set_mode(&id, mode).await;
            cx.update(|cx| {
                if store.guard(got, cx).is_none() {
                    Self::edit(&store.session, cx, |s| s.work_mode = before);
                }
            });
        });
    }

    /// Picking the agent's own level clears the override.
    pub fn set_effort(&self, effort: Option<Effort>, cx: &mut App) {
        let own = self.app.read(cx).active_agent().map(|a| a.effort.clone());
        let next = effort.filter(|e| Some(e) != own.as_ref());
        let s = self.session.read(cx);
        let (before, id) = (s.effort.clone(), s.id.clone());
        Self::edit(&self.session, cx, |s| s.effort.clone_from(&next));
        if id.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.set_effort(&id, next).await;
            cx.update(|cx| {
                if store.guard(got, cx).is_none() {
                    Self::edit(&store.session, cx, |s| s.effort = before);
                }
            });
        });
    }

    /// Full auto is asked about first.
    pub fn set_perm_mode(&self, mode: PermMode, cx: &mut App) {
        let routine = self.session.read(cx).routine_mode.clone();
        if mode == self.app.read(cx).perm_mode(routine.as_ref()) {
            return;
        }
        let own = routine.is_some();
        let id = self.session.read(cx).id.clone();
        let ask = (mode == PermMode::Full).then(|| {
            let scope = if own {
                "It applies to this conversation."
            } else {
                FULL_AUTO_EVERYWHERE
            };
            self.ask(full_auto_question(scope), cx)
        });
        self.spawn(cx, move |store, cx| async move {
            if let Some(answer) = ask
                && answer.await != Ok(Answered::Confirm)
            {
                return;
            }
            if own {
                cx.update(|cx| {
                    Self::edit(&store.session, cx, |s| s.routine_mode = Some(mode.clone()))
                });
                let got = store.client.set_routine_mode(&id, mode).await;
                cx.update(|cx| store.guard(got, cx));
                return;
            }
            cx.update(|cx| {
                Self::edit(&store.app, cx, |a| {
                    if let Some(c) = &mut a.config {
                        c.permissions = mode.clone();
                    }
                });
            });
            let patch = p::ConfigPatch {
                permissions: Some(mode.as_str().to_owned()),
                ..Default::default()
            };
            let got = store.client.update_config(&patch).await;
            cx.update(|cx| store.guard(got, cx));
        });
    }

    // Agents and MCP servers.

    /// Nothing is loaded by the choice.
    pub fn set_active_agent(&self, id: String, cx: &mut App) {
        if self
            .app
            .read(cx)
            .config
            .as_ref()
            .is_some_and(|c| c.agent == id)
        {
            return;
        }
        Self::edit(&self.session, cx, |s| {
            s.effort = None;
            s.usage.breakdown = None;
        });
        self.spawn(cx, move |store, mut cx| async move {
            let got = store.client.select_agent(&id).await;
            if cx.update(|cx| store.guard(got, cx)).is_some() {
                store.refresh_state(&mut cx).await;
            }
        });
    }

    pub fn load_mcp(&self, cx: &mut App) {
        self.spawn(cx, |store, cx| async move {
            let got = store.client.list_mcp().await;
            cx.update(|cx| {
                if let Some(list) = store.guard(got, cx) {
                    Self::edit(&store.app, cx, |a| a.mcp = list);
                }
            });
        });
    }

    /// Quiet, keeping the last answer.
    pub fn load_tool_debug(&self, cx: &mut App) {
        self.spawn(cx, |store, cx| async move {
            if let Ok(tools) = store.client.get_tools().await {
                cx.update(|cx| Self::edit(&store.app, cx, |a| a.tool_debug = Some(tools)));
            }
        });
    }

    // Git.

    /// Quiet: a stale list is better than a toast on every write.
    pub fn load_git(&self, cx: &mut App) {
        let project = self.app.read(cx).project_path.clone();
        let read = self.git.update(cx, |g, cx| {
            g.read += 1;
            if project.is_empty() {
                g.git = None;
                cx.notify();
            }
            g.read
        });
        if project.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let Ok(git) = store.client.get_git(&project).await else {
                return;
            };
            cx.update(|cx| {
                if store.git.read(cx).read == read && store.app.read(cx).project_path == project {
                    Self::edit(&store.git, cx, |g| g.git = Some(git));
                }
            });
        });
    }

    /// One git write, then a reread. The task answers None on a failure.
    pub fn git_action(
        &self,
        op: GitOp,
        body: p::GitAction,
        cx: &mut App,
    ) -> Task<Option<GitActionReply>> {
        let store = self.clone();
        let project = self.app.read(cx).project_path.clone();
        cx.spawn(async move |cx| {
            let got = store.client.git_action(&project, op, body).await;
            cx.update(|cx| {
                store.load_git(cx);
                match got {
                    Ok(reply) => {
                        if !reply.push_error.is_empty() {
                            store.toast(&reply.push_error, ToastKind::Warn, false, cx);
                        }
                        Some(reply)
                    }
                    Err(e) => {
                        store.toast(&e.message, ToastKind::Error, false, cx);
                        None
                    }
                }
            })
        })
    }

    // Processes.

    /// Quiet: the stream carries the tails.
    pub fn load_processes(&self, cx: &mut App) {
        let id = self.session.read(cx).id.clone();
        if id.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let Ok(procs) = store.client.list_processes(&id).await else {
                return;
            };
            cx.update(|cx| {
                if store.session.read(cx).id == id {
                    Self::edit(&store.procs, cx, |p| p.procs = procs);
                }
            });
        });
    }

    pub fn has_running_process(&self, cx: &App) -> bool {
        self.procs
            .read(cx)
            .procs
            .iter()
            .any(|p| p.status == ProcessStatus::Running)
    }

    pub fn stop_process(&self, proc: String, cx: &mut App) {
        self.on_session(
            cx,
            |c, id| async move { c.stop_process(&id, &proc).await },
            |_, (), _| {},
        );
    }

    pub fn shell_action(&self, call: String, action: ShellAction, cx: &mut App) {
        self.on_session(
            cx,
            move |c, id| async move { c.shell_action(&id, &call, action).await },
            |_, (), _| {},
        );
    }

    pub fn load_process_output(&self, proc: String, cx: &mut App) {
        let id = self.session.read(cx).id.clone();
        if id.is_empty() {
            return;
        }
        Self::edit(&self.procs, cx, |p| {
            p.errors.remove(&proc);
        });
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.process_output(&id, &proc).await;
            cx.update(|cx| {
                if store.session.read(cx).id != id {
                    return;
                }
                Self::edit(&store.procs, cx, |p| match got {
                    Ok(out) => {
                        p.output.insert(proc, out);
                    }
                    Err(e) => {
                        p.errors.insert(proc, e.message);
                    }
                });
            });
        });
    }

    // Subagent runs.

    fn close_runs(&self, cx: &mut App) {
        self.tasks.borrow_mut().run = None;
        Self::edit(&self.runs, cx, |r| *r = RunsData::default());
    }

    /// One run is followed at a time.
    pub fn open_run(&self, id: String, cx: &mut App) {
        self.close_runs(cx);
        Self::edit(&self.runs, cx, |r| r.run_id.clone_from(&id));
        let store = self.clone();
        let task = cx.spawn(async move |cx| {
            let got = read_session(&store.client, &id, cx).await;
            let Some(t) = cx.update(|cx| store.guard(got, cx)) else {
                return;
            };
            cx.update(|cx| {
                Self::edit(&store.session, cx, |s| {
                    s.note_run(&id, t.status, None, None, None)
                });
                Self::edit(&store.runs, cx, |r| r.items = t.items);
            });
            let mut stream = store.client.events(&id);
            loop {
                let (first, back) = next_event(stream, cx).await;
                stream = back;
                let Some(first) = first else { break };
                if streaming(&first) {
                    cx.background_executor().timer(FRAME).await;
                }
                let (batch, back) = drain(stream, first, cx).await;
                stream = back;
                cx.update(|cx| {
                    Self::edit(&store.runs, cx, |r| {
                        for event in batch {
                            match event {
                                E::Resync { transcript } => r.items = transcript.items,
                                E::Message { .. } => add_message(&mut r.items, &event, false),
                                other => {
                                    apply_event(&mut r.items, &other);
                                }
                            }
                        }
                    });
                });
            }
        });
        self.tasks.borrow_mut().run = Some(task);
    }

    // The dock and its files.

    pub fn artifacts(&self, cx: &App) -> Vec<Artifact> {
        self.dock.read(cx).artifacts(
            &self.session.read(cx).items,
            &self.app.read(cx).project_path,
        )
    }

    fn mark_announced(&self, cx: &mut App) {
        let list = self.artifacts(cx);
        Self::edit(&self.dock, cx, |d| d.mark_announced(&list));
    }

    fn announce(&self, cx: &mut App) {
        let list = self.artifacts(cx);
        Self::edit(&self.dock, cx, |d| d.announce(&list));
    }

    /// Announces the opened files without reading the transcript.
    fn announce_opened(&self, cx: &mut App) {
        let dock = self.dock.read(cx);
        if dock.open_files.is_empty() {
            return;
        }
        let list = crate::artifacts::project_artifacts(&dock.open_files, &dock.files, &[]);
        Self::edit(&self.dock, cx, |d| d.announce(&list));
    }

    pub fn close_panel(&self, cx: &mut App) {
        let busy = self.session.read(cx).status != client::TurnStatus::Idle;
        Self::edit(&self.dock, cx, |d| d.close(busy));
        self.close_runs(cx);
    }

    pub fn show_section(&self, section: Section, cx: &mut App) {
        Self::edit(&self.dock, cx, |d| d.show_section(section));
    }

    pub fn toggle_section(&self, section: Section, cx: &mut App) {
        let d = self.dock.read(cx);
        if d.panel && d.section == section {
            return self.close_panel(cx);
        }
        let browse = section == Section::Files && d.artifact_id.is_empty();
        self.show_section(section, cx);
        if browse {
            self.browse(String::new(), cx);
        }
    }

    pub fn show_processes(&self, proc: Option<String>, cx: &mut App) {
        self.show_section(Section::Processes, cx);
        if let Some(proc) = proc {
            Self::edit(&self.procs, cx, |p| p.open = proc);
        }
    }

    pub fn show_artifact(&self, id: &str, cx: &mut App) {
        let newest = self.artifacts(cx).last().map(|a| a.id.clone());
        Self::edit(&self.dock, cx, |d| d.show_artifact(id, newest.as_deref()));
    }

    pub fn close_tab(&self, id: &str, cx: &mut App) {
        Self::edit(&self.dock, cx, |d| d.close_tab(id));
    }

    pub fn open_attachment(&self, key: String, cx: &mut App) {
        Self::edit(&self.dock, cx, |d| {
            d.show_section(Section::Attachments);
            d.attachment = key;
        });
    }

    /// Browses the project, with a conversation open or not, since the panel
    /// reads a project before its first message.
    pub fn browse(&self, path: String, cx: &mut App) {
        Self::edit(&self.dock, cx, |d| {
            d.show_section(Section::Files);
            d.artifact_id.clear();
        });
        let project = self.app.read(cx).project_path.clone();
        if project.is_empty() {
            return;
        }
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.list_dir(&project, &path).await;
            cx.update(|cx| {
                if store.app.read(cx).project_path != project {
                    return;
                }
                Self::edit(&store.dock, cx, |d| match got {
                    Ok(dir) => {
                        d.browse_dir = Some(dir);
                        d.browse_error.clear();
                    }
                    Err(e) => d.browse_error = e.message,
                });
            });
        });
    }

    /// Reads a file into the panel's cache. `loud` toasts a failure.
    pub fn load_file(&self, raw: &str, loud: bool, cx: &mut App) {
        self.read_file(raw, loud, None, cx);
    }

    /// Opens a file in the panel, marking the line a link named.
    pub fn open_file(&self, raw: &str, line: i64, cx: &mut App) {
        self.read_file(raw, true, Some(line), cx);
    }

    /// Opens what a file name in a text points at: the one path the session
    /// wrote that ends in it, or the path as given.
    pub fn open_link(&self, raw: &str, line: i64, cx: &mut App) {
        let root = &self.app.read(cx).project_path;
        let written = crate::artifacts::written_paths(&self.session.read(cx).items, root);
        let path = written_match(&in_project(raw, root), &written).to_owned();
        self.open_file(&path, line, cx);
    }

    fn read_file(&self, raw: &str, loud: bool, open: Option<i64>, cx: &mut App) {
        let project = self.app.read(cx).project_path.clone();
        if project.is_empty() {
            return;
        }
        let path = in_project(raw, &project);
        self.spawn(cx, move |store, cx| async move {
            let got = store.client.read_file(&project, &path).await;
            cx.update(|cx| {
                if store.app.read(cx).project_path != project {
                    return;
                }
                match got {
                    Ok(file) => {
                        let path = file.path.clone();
                        Self::edit(&store.dock, cx, |d| {
                            d.file_errors.remove(&path);
                            d.files.insert(path.clone(), file);
                            if let Some(line) = open {
                                if !d.open_files.contains(&path) {
                                    d.open_files.push(path.clone());
                                }
                                if line > 0 {
                                    d.mark = Some(FileRef {
                                        path: path.clone(),
                                        line,
                                    });
                                }
                            }
                        });
                        if open.is_some() {
                            store.show_artifact(&file_artifact_id(&path), cx);
                        }
                    }
                    Err(e) => {
                        Self::edit(&store.dock, cx, |d| {
                            d.file_errors.insert(path, e.message.clone());
                        });
                        if loud {
                            store.toast(&e.message, ToastKind::Error, false, cx);
                        }
                    }
                }
            });
        });
    }
}
