use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use client::protocol::{GitBranches, GitCommit, GitCommitFile, GitFile, GitStatus};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FocusHandle, Global, ListAlignment, ListState, SharedString,
    Subscription, Window, div, px,
};
use state::Store;
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::input::{AreaState, InputEvent, LineState, area_state, line_state};
use ui::{Button, EmptyState, Icon, Variant};

use crate::model::{Side, branch_name, drawable};

/// Whether the commit box is open, kept while the section is closed.
#[derive(Default)]
pub(crate) struct ComposerOpen(pub bool);

impl Global for ComposerOpen {}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Menu {
    #[default]
    None,
    Branch,
    More,
    Commit,
}

/// One row of either list.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Entry {
    Head(Side),
    File(Side, usize),
    Diff(Side, usize),
    Hidden,
    Dirty,
    Commit(usize),
    Body(usize),
    CommitFile(usize, usize),
    Acts(usize),
}

/// A list and what it holds. Rows keep their key across rereads, so the scroll
/// position stays where the reader left it.
pub(crate) struct Rows {
    pub state: ListState,
    pub entries: Vec<Entry>,
    keys: Vec<(String, u64)>,
}

impl Rows {
    fn new() -> Rows {
        Rows {
            state: ListState::new(0, ListAlignment::Top, px(200.0)),
            entries: Vec::new(),
            keys: Vec::new(),
        }
    }

    fn set(&mut self, rows: Vec<(Entry, String, u64)>) {
        let old = std::mem::take(&mut self.keys);
        self.entries = rows.iter().map(|r| r.0).collect();
        self.keys = rows.into_iter().map(|r| (r.1, r.2)).collect();
        let same = |a: &(String, u64), b: &(String, u64)| a.0 == b.0;
        let head = old
            .iter()
            .zip(&self.keys)
            .take_while(|(a, b)| same(a, b))
            .count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(self.keys[head..].iter().rev())
            .take_while(|(a, b)| same(a, b))
            .count();
        let (old_end, new_end) = (old.len() - tail, self.keys.len() - tail);
        if old_end > head || new_end > head {
            self.state.splice(head..old_end, new_end - head);
        }
        let kept = (0..head)
            .map(|i| (i, i))
            .chain((0..tail).map(|i| (old_end + i, new_end + i)));
        for (was, is) in kept {
            if old[was].1 != self.keys[is].1 {
                self.state.remeasure_items(is..is + 1);
            }
        }
    }
}

pub struct GitView {
    pub(crate) status: Option<Rc<GitStatus>>,
    pub(crate) history_shown: bool,
    /// Opened file rows, so a reread after a write keeps them open.
    pub(crate) opened: HashSet<(Side, String)>,
    /// The focus of each file row that has been drawn.
    pub(crate) rows: HashMap<SharedString, FocusHandle>,
    pub(crate) docs: HashMap<(Side, String), Arc<code::Doc>>,
    pub(crate) hovered: Option<SharedString>,
    pub(crate) menu: Menu,
    pub(crate) drafting: bool,
    pub(crate) branches: Option<GitBranches>,
    /// The commit the next new branch starts from.
    pub(crate) start_from: Option<GitCommit>,
    pub(crate) history: Vec<GitCommit>,
    pub(crate) open_commit: String,
    pub(crate) commit_files: HashMap<String, Vec<GitCommitFile>>,
    pub(crate) changes: Rows,
    pub(crate) log: Rows,
    pub(crate) summary: Entity<LineState>,
    pub(crate) body: Entity<AreaState>,
    pub(crate) query: Entity<LineState>,
    seen: (String, String, String),
    _subscriptions: Vec<Subscription>,
}

impl GitView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> GitView {
        let store = cx.global::<Store>().clone();
        let held = store.git.read(cx).message.clone();
        let (first, rest) = held.split_once('\n').unwrap_or((&held, ""));
        let (first, rest) = (first.to_owned(), rest.to_owned());
        let summary = line_state("Summary", window, cx);
        let body = area_state("Description", 3, 3, window, cx);
        let query = line_state("Find or create a branch", window, cx);
        summary.update(cx, |s, cx| s.set_value(first, window, cx));
        body.update(cx, |s, cx| s.set_value(rest, window, cx));
        let subscriptions = vec![
            cx.observe(&store.git, |this, _, cx| this.sync(cx)),
            cx.observe(&store.app, |_, _, cx| cx.notify()),
            cx.observe(&store.session, |_, _, cx| cx.notify()),
            cx.subscribe_in(&summary, window, |this, _, e: &InputEvent, window, cx| {
                this.typed(e, window, cx)
            }),
            cx.subscribe_in(&body, window, |this, _, e: &InputEvent, window, cx| {
                this.typed(e, window, cx)
            }),
            cx.subscribe_in(
                &query,
                window,
                |this, _, e: &InputEvent, window, cx| match e {
                    InputEvent::PressEnter { .. } => this.branch_enter(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        if store.git.read(cx).git.is_none() {
            store.load_git(cx);
        }
        let mut view = GitView {
            status: None,
            history_shown: false,
            opened: HashSet::new(),
            rows: HashMap::new(),
            docs: HashMap::new(),
            hovered: None,
            menu: Menu::None,
            drafting: false,
            branches: None,
            start_from: None,
            history: Vec::new(),
            open_commit: String::new(),
            commit_files: HashMap::new(),
            changes: Rows::new(),
            log: Rows::new(),
            summary,
            body,
            query,
            seen: Default::default(),
            _subscriptions: subscriptions,
        };
        view.sync(cx);
        view
    }

    /// Opens the diff under a file's row, as a press on the row does.
    pub fn expand(&mut self, staged: bool, path: &str, cx: &mut Context<Self>) {
        let side = if staged { Side::Staged } else { Side::Unstaged };
        self.opened.insert((side, path.to_owned()));
        self.rebuild();
        cx.notify();
    }

    /// How far the list is scrolled, for a speed test.
    pub fn scroll_offset(&self) -> f32 {
        let state = if self.history_shown {
            &self.log.state
        } else {
            &self.changes.state
        };
        -f32::from(state.scroll_px_offset_for_scrollbar().y)
    }

    /// Takes the store's last read and rebuilds the rows.
    pub(crate) fn sync(&mut self, cx: &mut Context<Self>) {
        let store = cx.global::<Store>().clone();
        let status = store
            .git
            .read(cx)
            .git
            .as_ref()
            .filter(|g| g.available && g.repo)
            .and_then(|g| g.status.clone())
            .map(Rc::new);
        self.status = status;
        let project = store.app.read(cx).project_path.clone();
        let seen = self.status.as_ref().map_or_else(Default::default, |s| {
            (project.clone(), s.head.clone(), s.branch.clone())
        });
        if seen != self.seen {
            if !self.seen.0.is_empty() && seen.0 != self.seen.0 {
                self.opened.clear();
                self.rows.clear();
                self.history.clear();
                self.commit_files.clear();
                self.open_commit.clear();
                self.branches = None;
            }
            self.seen = seen;
            if self.history_shown {
                self.load_history(cx);
            }
        }
        self.rebuild();
        cx.notify();
    }

    /// The rows of both lists, and the documents of the opened files.
    pub(crate) fn rebuild(&mut self) {
        let Some(status) = self.status.clone() else {
            self.changes.set(Vec::new());
            self.log.set(Vec::new());
            self.docs.clear();
            return;
        };
        let mut rows = Vec::new();
        let mut docs = HashMap::new();
        for side in [Side::Staged, Side::Unstaged] {
            let files = side.files(&status);
            if files.is_empty() {
                continue;
            }
            let name = side.name();
            rows.push((Entry::Head(side), format!("h:{name}"), files.len() as u64));
            for (i, f) in files.iter().enumerate() {
                let key = (side, f.path.clone());
                let open = drawable(f) && self.opened.contains(&key);
                rows.push((
                    Entry::File(side, i),
                    format!("f:{name}:{}", f.path),
                    u64::from(open),
                ));
                if !open {
                    continue;
                }
                let print = fingerprint(f);
                let doc = self
                    .docs
                    .remove(&key)
                    .filter(|d| d.id() != 0 && self.printed(&key) == Some(print))
                    .unwrap_or_else(|| {
                        let hunks = f.hunks.as_deref().unwrap_or_default();
                        Arc::new(code::Doc::diff(hunks, f.omitted, &f.path))
                    });
                docs.insert(key, doc);
                rows.push((Entry::Diff(side, i), format!("d:{name}:{}", f.path), print));
            }
        }
        if status.hidden > 0 {
            rows.push((Entry::Hidden, "hidden".into(), status.hidden as u64));
        }
        self.changes.set(rows);
        self.docs = docs;

        let mut rows = Vec::new();
        if !status.staged.is_empty() || !status.unstaged.is_empty() {
            rows.push((Entry::Dirty, "dirty".into(), 0));
        }
        for (i, c) in self.history.iter().enumerate() {
            let open = self.open_commit == c.hash;
            rows.push((Entry::Commit(i), c.hash.clone(), u64::from(open)));
            if !open {
                continue;
            }
            if !c.body.is_empty() {
                rows.push((Entry::Body(i), format!("b:{}", c.hash), 0));
            }
            for (j, f) in self
                .commit_files
                .get(&c.hash)
                .into_iter()
                .flatten()
                .enumerate()
            {
                rows.push((
                    Entry::CommitFile(i, j),
                    format!("c:{}:{}", c.hash, f.path),
                    0,
                ));
            }
            rows.push((Entry::Acts(i), format!("a:{}", c.hash), 0));
        }
        self.log.set(rows);
    }

    /// The fingerprint the diff row of this file was last built with.
    fn printed(&self, key: &(Side, String)) -> Option<u64> {
        let name = format!("d:{}:{}", key.0.name(), key.1);
        self.changes.printed(&name)
    }

    pub(crate) fn file(&self, side: Side, i: usize) -> Option<&GitFile> {
        side.files(self.status.as_deref()?).get(i)
    }

    fn typed(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.keep_message(cx);
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: true, ..
            } => self.commit(false, false, window, cx),
            _ => {}
        }
    }

    /// The store holds the message while the section is closed.
    pub(crate) fn keep_message(&self, cx: &mut Context<Self>) {
        let summary = self.summary.read(cx).value();
        let body = self.body.read(cx).value();
        let text = if summary.is_empty() && body.is_empty() {
            String::new()
        } else {
            format!("{summary}\n{body}")
        };
        let store = cx.global::<Store>().clone();
        store.git.update(cx, |g, _| g.message = text);
    }

    pub(crate) fn composing(cx: &App) -> bool {
        cx.try_global::<ComposerOpen>().is_some_and(|c| c.0)
    }

    fn empty(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let block =
            |icon, title: &'static str, text: SharedString| EmptyState::new(icon, title, text);
        let button = |id: &'static str, variant, label: &'static str| {
            div()
                .mt(u(8.0))
                .child(Button::new(id).variant(variant).small().label(label))
        };
        let store = cx.global::<Store>().clone();
        let Some(git) = store.git.read(cx).git.as_ref() else {
            return Some(div().into_any_element());
        };
        if !git.available {
            return Some(
                block(
                    Icon::GitBranch,
                    "Git is required",
                    "Install git and this section shows the working tree, commits and branches for the project.".into(),
                )
                .child(
                    button("git-again", Variant::Ghost, "Check again").id("git-again-row").on_click(
                        |_, _, cx| cx.global::<Store>().clone().load_git(cx),
                    ),
                )
                .into_any_element(),
            );
        }
        if self.status.is_none() {
            return Some(
                block(
                    Icon::GitBranch,
                    "Not a git repository",
                    "This folder has no repository. Initialize one to track changes, commit and branch.".into(),
                )
                .child(
                    button("git-init", Variant::Primary, "Initialize repository")
                        .id("git-init-row")
                        .on_click(cx.listener(|this, _, _, cx| this.init_repository(cx))),
                )
                .into_any_element(),
            );
        }
        let status = self.status.as_deref()?;
        let clean = status.staged.is_empty() && status.unstaged.is_empty();
        let name = branch_name(status);
        if self.history_shown {
            return (self.history.is_empty() && clean).then(|| {
                block(
                    Icon::ClockCounterClockwise,
                    "No commits yet",
                    format!("Commits on {name} show here.").into(),
                )
                .into_any_element()
            });
        }
        clean.then(|| {
            block(
                Icon::Check,
                "Working tree clean",
                format!("Nothing to commit on {name}.").into(),
            )
            .child(
                button("git-show-history", Variant::Ghost, "Show history")
                    .id("git-show-history-row")
                    .on_click(cx.listener(|this, _, _, cx| this.show_history(true, cx))),
            )
            .into_any_element()
        })
    }
}

impl Rows {
    fn printed(&self, key: &str) -> Option<u64> {
        self.keys.iter().find(|k| k.0 == key).map(|k| k.1)
    }
}

fn fingerprint(f: &GitFile) -> u64 {
    let mut hash = DefaultHasher::new();
    f.omitted.hash(&mut hash);
    for h in f.hunks.iter().flatten() {
        (h.old_start, h.old_lines, h.new_start, h.new_lines).hash(&mut hash);
        h.section.hash(&mut hash);
        for line in &h.lines {
            std::mem::discriminant(&line.kind).hash(&mut hash);
            line.text.hash(&mut hash);
        }
    }
    hash.finish()
}

impl Render for GitView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = cx.theme().text;
        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .sans()
            .text_color(text)
            .text_size(u(14.0))
            .line_height(u(21.0));
        let toolbar = self.toolbar(window, cx);
        if let Some(empty) = self.empty(cx) {
            return root.child(toolbar).child(empty);
        }
        if self.history_shown {
            let list = self.history_list(cx);
            root.child(toolbar).child(list)
        } else {
            let list = self.changes_list(window, cx);
            let commit = self.commit_box(window, cx);
            root.child(toolbar).child(list).child(commit)
        }
    }
}
