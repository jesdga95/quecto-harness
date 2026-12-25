//! What the section asks of the server. Every call runs on its own task, so
//! nothing here waits for another.

use client::protocol::{GitAction, GitCommit, GitHunk};
use client::{ApiError, GitOp};
use gpui::{ClipboardItem, Context, Window};
use state::Store;
use state::notices::{Answered, ConfirmRequest, ToastKind};

use crate::model::{Side, branch_name, commit_message, discard_body, hunk_ref};
use crate::view::{ComposerOpen, GitView, Menu};

fn store(cx: &Context<GitView>) -> Store {
    cx.global::<Store>().clone()
}

fn project(store: &Store, cx: &Context<GitView>) -> String {
    store.app.read(cx).project_path.clone()
}

pub(crate) fn toast(text: &str, kind: ToastKind, cx: &mut gpui::App) {
    cx.global::<Store>().clone().toast(text, kind, false, cx);
}

fn failed(err: &ApiError, cx: &mut gpui::App) {
    toast(&err.message, ToastKind::Error, cx);
}

impl GitView {
    /// One write, then `done` if it went through.
    fn write(
        &mut self,
        op: GitOp,
        body: GitAction,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, client::GitActionReply, &mut Context<Self>) + 'static,
    ) {
        let task = store(cx).git_action(op, body, cx);
        cx.spawn(async move |this, cx| {
            if let Some(reply) = task.await {
                let _ = this.update(cx, |this, cx| done(this, reply, cx));
            }
        })
        .detach();
    }

    pub(crate) fn paths(&mut self, op: GitOp, paths: Vec<String>, cx: &mut Context<Self>) {
        let body = GitAction {
            paths: Some(paths),
            ..Default::default()
        };
        self.write(op, body, cx, |_, _, _| {});
    }

    /// Asks, then runs `go` with the answer unless it was Cancel.
    fn ask(
        &mut self,
        request: ConfirmRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, Answered, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let answer = store(cx).ask(request, cx);
        cx.spawn_in(window, async move |this, cx| match answer.await {
            Ok(Answered::Cancel) | Err(_) => {}
            Ok(choice) => {
                let _ = this.update_in(cx, |this, window, cx| go(this, choice, window, cx));
            }
        })
        .detach();
    }

    pub(crate) fn discard(
        &mut self,
        paths: Vec<String>,
        untracked: bool,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (body, label) = discard_body(untracked);
        let request = ConfirmRequest {
            title,
            body: body.into(),
            confirm_label: label.into(),
            destructive: true,
            alternate_label: None,
        };
        self.ask(request, window, cx, |this, _, _, cx| {
            this.paths(GitOp::Discard, paths, cx)
        });
    }

    pub(crate) fn hunk(
        &mut self,
        path: &str,
        side: Side,
        hunk: &GitHunk,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = GitAction {
            action: Some(action.into()),
            hunk: Some(hunk_ref(path, side, hunk)),
            ..Default::default()
        };
        if action != "discard" {
            return self.write(GitOp::Hunk, body, cx, |_, _, _| {});
        }
        let request = ConfirmRequest {
            title: "Discard this hunk?".into(),
            body: "Its lines go back to how they were staged or committed. This cannot be undone."
                .into(),
            confirm_label: "Discard".into(),
            destructive: true,
            alternate_label: None,
        };
        self.ask(request, window, cx, |this, _, _, cx| {
            this.write(GitOp::Hunk, body, cx, |_, _, _| {})
        });
    }

    pub(crate) fn can_commit(&self, cx: &gpui::App) -> bool {
        !self.summary.read(cx).value().trim().is_empty()
            && self
                .status
                .as_deref()
                .is_some_and(|s| crate::model::commit_count(s) > 0)
    }

    pub(crate) fn commit(
        &mut self,
        push: bool,
        amend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = Menu::None;
        let Some(status) = self.status.clone() else {
            return;
        };
        // An amend may only reword, so it needs neither a summary nor a change.
        if !amend && !self.can_commit(cx) {
            return;
        }
        let message = commit_message(&self.summary.read(cx).value(), &self.body.read(cx).value());
        let branch = branch_name(&status);
        let body = GitAction {
            message: Some(message),
            amend: amend.then_some(true),
            push: push.then_some(true),
            all: Some(status.staged.is_empty() && !amend),
            ..Default::default()
        };
        let task = store(cx).git_action(GitOp::Commit, body, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(reply) = task.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_message("", "", window, cx);
                cx.set_global(ComposerOpen(false));
                if reply.push_error.is_empty() {
                    let verb = if amend { "Amended" } else { "Committed" };
                    let pushed = if push { " and pushed" } else { "" };
                    let text = format!("{verb} {} to {branch}{pushed}", reply.hash);
                    toast(&text, ToastKind::Ok, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_message(
        &mut self,
        summary: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (summary, body) = (summary.to_owned(), body.to_owned());
        self.summary
            .update(cx, |s, cx| s.set_value(summary, window, cx));
        self.body.update(cx, |s, cx| s.set_value(body, window, cx));
        self.keep_message(cx);
        cx.notify();
    }

    pub(crate) fn compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_global(ComposerOpen(true));
        self.menu = Menu::None;
        self.summary.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = store(cx);
        let session = store.session.read(cx).id.clone();
        if session.is_empty() || self.drafting {
            return;
        }
        cx.set_global(ComposerOpen(true));
        self.drafting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let got = store.client.git_draft(&session).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.drafting = false;
                match got {
                    Ok(d) => this.set_message(&d.summary, &d.body, window, cx),
                    Err(e) => failed(&e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn show_history(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.history_shown = shown;
        self.hovered = None;
        if shown {
            self.load_history(cx);
        }
        cx.notify();
    }

    pub(crate) fn load_history(&mut self, cx: &mut Context<Self>) {
        let store = store(cx);
        let project = project(&store, cx);
        cx.spawn(async move |this, cx| {
            let got = store.client.git_log(&project).await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(commits) => {
                        this.history = commits;
                        this.rebuild();
                    }
                    Err(e) => failed(&e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        self.open_commit = if self.open_commit == hash {
            String::new()
        } else {
            hash.clone()
        };
        self.rebuild();
        cx.notify();
        if self.open_commit.is_empty() || self.commit_files.contains_key(&hash) {
            return;
        }
        let store = store(cx);
        let project = project(&store, cx);
        cx.spawn(async move |this, cx| {
            let got = store.client.git_show(&project, &hash).await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(files) => {
                        this.commit_files.insert(hash, files);
                        this.rebuild();
                    }
                    Err(e) => failed(&e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn open_branches(
        &mut self,
        from: Option<GitCommit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = match &from {
            Some(c) => format!("Name a branch from {}", c.short),
            None => "Find or create a branch".into(),
        };
        self.query.update(cx, |q, cx| {
            q.set_value("", window, cx);
            q.set_placeholder(placeholder, window, cx);
            q.focus(window, cx);
        });
        self.start_from = from;
        self.menu = Menu::Branch;
        cx.notify();
        let store = store(cx);
        let project = project(&store, cx);
        cx.spawn(async move |this, cx| {
            let got = store.client.git_branches(&project).await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok(branches) => this.branches = Some(branches),
                    Err(e) => failed(&e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The typed text, with the local and remote branches that hold it.
    pub(crate) fn matches(
        &self,
        cx: &gpui::App,
    ) -> (String, Vec<client::protocol::GitBranch>, Vec<String>, bool) {
        let q = self.query.read(cx).value().trim().to_owned();
        let low = q.to_lowercase();
        let (mut local, mut remote) = (Vec::new(), Vec::new());
        let mut exists = false;
        if let Some(b) = &self.branches {
            local = b
                .local
                .iter()
                .filter(|b| b.name.to_lowercase().contains(&low))
                .cloned()
                .collect();
            remote = b
                .remote
                .iter()
                .flatten()
                .filter(|b| b.to_lowercase().contains(&low))
                .cloned()
                .collect();
            exists = b.local.iter().any(|b| b.name == q);
        }
        let create = !q.is_empty() && !exists;
        (q, local, remote, create)
    }

    pub(crate) fn branch_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (_, local, remote, create) = self.matches(cx);
        if create && (self.start_from.is_some() || local.is_empty()) {
            self.create_branch(cx);
        } else if let Some(b) = local.first() {
            self.switch_to(b.name.clone(), window, cx);
        } else if let Some(name) = remote.first() {
            self.switch_to(name.clone(), window, cx);
        }
    }

    pub(crate) fn switch_to(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = Menu::None;
        cx.notify();
        let Some(status) = self.status.clone() else {
            return;
        };
        if name == status.branch {
            return;
        }
        let n = crate::model::changed_paths(&status);
        if n == 0 {
            return self.checkout(name, false, cx);
        }
        let files = if n == 1 { "file has" } else { "files have" };
        let request = ConfirmRequest {
            title: format!("Switch to {name}?"),
            body: format!(
                "{n} {files} uncommitted changes. Bring them to {name}, or stash them and switch."
            ),
            confirm_label: "Bring changes".into(),
            destructive: false,
            alternate_label: Some("Stash and switch".into()),
        };
        self.ask(request, window, cx, |this, choice, _, cx| {
            this.checkout(name, choice == Answered::Alternate, cx)
        });
    }

    fn checkout(&mut self, name: String, stash: bool, cx: &mut Context<Self>) {
        let body = GitAction {
            branch: Some(name.clone()),
            stash: Some(stash),
            ..Default::default()
        };
        self.write(GitOp::Checkout, body, cx, move |_, _, cx| {
            let text = if stash {
                format!("Stashed the changes and switched to {name}")
            } else {
                format!("Switched to {name}")
            };
            toast(&text, ToastKind::Ok, cx);
        });
    }

    pub(crate) fn create_branch(&mut self, cx: &mut Context<Self>) {
        let name = self.query.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.menu = Menu::None;
        cx.notify();
        let start = self.start_from.as_ref().map(|c| c.hash.clone());
        let body = GitAction {
            branch: Some(name.clone()),
            create: Some(true),
            start,
            ..Default::default()
        };
        self.write(GitOp::Checkout, body, cx, move |this, _, cx| {
            this.start_from = None;
            toast(&format!("Created {name}"), ToastKind::Ok, cx);
        });
    }

    /// Fetch, pull, push and stash.
    pub(crate) fn run(&mut self, op: GitOp, cx: &mut Context<Self>) {
        self.menu = Menu::None;
        cx.notify();
        let branch = self.status.as_deref().map(branch_name).unwrap_or_default();
        self.write(op, GitAction::default(), cx, move |_, _, cx| {
            let text = match op {
                GitOp::Fetch => "Fetched".into(),
                GitOp::Pull => "Pulled".into(),
                GitOp::Push => format!("Pushed {branch}"),
                _ => "Stashed every change".into(),
            };
            toast(&text, ToastKind::Ok, cx);
        });
    }

    pub(crate) fn copy_diff(&mut self, cx: &mut Context<Self>) {
        self.menu = Menu::None;
        cx.notify();
        let store = store(cx);
        let project = project(&store, cx);
        cx.spawn(async move |_, cx| {
            let got = store.client.git_patch(&project).await;
            cx.update(|cx| match got {
                Ok(patch) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(patch));
                    toast("Copied the diff", ToastKind::Ok, cx);
                }
                Err(e) => failed(&e, cx),
            });
        })
        .detach();
    }

    pub(crate) fn undo(&mut self, c: GitCommit, window: &mut Window, cx: &mut Context<Self>) {
        let branch = self.status.as_deref().map(branch_name).unwrap_or_default();
        let request = ConfirmRequest {
            title: "Undo this commit?".into(),
            body: format!(
                "{} is taken off {branch}. Its changes stay, staged.",
                c.subject
            ),
            confirm_label: "Undo commit".into(),
            destructive: false,
            alternate_label: None,
        };
        self.ask(request, window, cx, move |_, _, window, cx| {
            let task = store(cx).git_action(GitOp::Undo, GitAction::default(), cx);
            cx.spawn_in(window, async move |this, cx| {
                if task.await.is_none() {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.summary.read(cx).value().is_empty() {
                        this.set_message(&c.subject, &c.body, window, cx);
                        cx.set_global(ComposerOpen(true));
                    }
                    this.show_history(false, cx);
                });
            })
            .detach();
        });
    }

    pub(crate) fn init_repository(&mut self, cx: &mut Context<Self>) {
        let store = store(cx);
        let project = project(&store, cx);
        cx.spawn(async move |_, cx| {
            let got = store.client.git_init(&project).await;
            cx.update(|cx| {
                match got {
                    Ok(()) => toast("Initialized a repository", ToastKind::Ok, cx),
                    Err(e) => failed(&e, cx),
                }
                store.load_git(cx);
            });
        })
        .detach();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        store(cx).load_git(cx);
        if self.history_shown {
            self.load_history(cx);
        }
    }
}
