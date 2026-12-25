//! The Git panel. Nothing here waits for a running turn.

use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use git::{Checkout, Commit, Error, HunkAction, Repo};
use hyper::StatusCode;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// How many commits the history lists.
const LOG_LIMIT: usize = 60;
const NO_PROJECT: &str = "No project at that path: add it first";

body! {
    struct Init("", "struct { Project string \"json:\\\"project\\\"\" }") {
        project: String => "project",
    }
    struct HunkRef("HunkRef", "git.HunkRef") {
        path: String => "path",
        staged: bool => "staged",
        old_start: i64 => "old_start",
        old_lines: i64 => "old_lines",
        new_start: i64 => "new_start",
        new_lines: i64 => "new_lines",
    }
    struct Action("", "struct { Project string \"json:\\\"project\\\"\" }") {
        project: String => "project",
        paths: Vec<String> => "paths",
        hunk: Option<HunkRef> => "hunk",
        action: String => "action",
        message: String => "message",
        amend: bool => "amend",
        all: bool => "all",
        push: bool => "push",
        branch: String => "branch",
        create: bool => "create",
        start: String => "start",
        stash: bool => "stash",
    }
}

/// What git said, which is the only account of why.
fn said(e: &Error) -> String {
    match e {
        Error::Command { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

fn failed(what: &str, e: &Error) -> Reply {
    let status = if *e == Error::Missing {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::CONFLICT
    };
    reply::error(status, format!("{what} failed: {}", said(e)))
}

/// The repository of a listed project. A missing git and a folder outside any
/// repository are states the panel draws, so they answer 200 with a flag.
async fn open(app: &App, cancel: &CancellationToken, project: &str) -> Result<Repo, Reply> {
    if !app.cfg.has_project(project) {
        return Err(reply::error(StatusCode::NOT_FOUND, NO_PROJECT));
    }
    let absent =
        |available: bool| reply::ok(&Obj::new().put("available", &available).put("repo", &false));
    match Repo::open(cancel, Path::new(project)).await {
        Ok(repo) => Ok(repo),
        Err(Error::Missing) => Err(absent(false)),
        Err(Error::NotRepo) => Err(absent(true)),
        Err(e) => Err(failed("Read the repository", &e)),
    }
}

/// Answers a read of the repository the query names. It ends if the reader goes.
async fn read(
    app: &Arc<App>,
    req: &Req,
    answer: impl AsyncFnOnce(Repo, &CancellationToken) -> Result<Reply, Reply>,
) -> Result<Reply, Reply> {
    let cancel = req.gone.child_token();
    let _done = cancel.clone().drop_guard();
    let repo = open(app, &cancel, &req.query("project")).await?;
    answer(repo, &cancel).await
}

pub async fn status(app: &Arc<App>, req: Req) -> Result<Reply, Reply> {
    read(app, &req, async |repo, cancel| {
        let status = repo.status(cancel).await;
        let status = status.map_err(|e| failed("Read the status", &e))?;
        Ok(reply::ok(
            &Obj::new()
                .put("available", &true)
                .put("repo", &true)
                .put("status", &status),
        ))
    })
    .await
}

pub async fn log(app: &Arc<App>, req: Req) -> Result<Reply, Reply> {
    read(app, &req, async |repo, cancel| {
        let commits = repo.log(cancel, LOG_LIMIT).await;
        let commits = commits.map_err(|e| failed("Read the history", &e))?;
        Ok(reply::ok(&Obj::new().put("commits", &commits)))
    })
    .await
}

pub async fn show(app: &Arc<App>, req: Req) -> Result<Reply, Reply> {
    let hash = req.query("hash");
    read(app, &req, async |repo, cancel| {
        if hash.is_empty() || hash.starts_with('-') {
            return Err(reply::error(
                StatusCode::BAD_REQUEST,
                "Name a commit by its hash",
            ));
        }
        let files = repo.show(cancel, &hash).await;
        let files = files.map_err(|e| failed("Read the commit", &e))?;
        Ok(reply::ok(&Obj::new().put("files", &files)))
    })
    .await
}

pub async fn branches(app: &Arc<App>, req: Req) -> Result<Reply, Reply> {
    read(app, &req, async |repo, cancel| {
        let found = repo.branches(cancel).await;
        let found = found.map_err(|e| failed("List the branches", &e))?;
        Ok(reply::ok(&found))
    })
    .await
}

pub async fn patch(app: &Arc<App>, req: Req) -> Result<Reply, Reply> {
    read(app, &req, async |repo, cancel| {
        let patch = repo.patch(cancel, false).await;
        let patch = patch.map_err(|e| failed("Build the diff", &e))?;
        Ok(reply::ok(&Obj::new().put("patch", &patch)))
    })
    .await
}

pub async fn init(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Init = req.json().await?;
    if !app.cfg.has_project(&body.project) {
        return Err(reply::error(StatusCode::NOT_FOUND, NO_PROJECT));
    }
    git::init(&CancellationToken::new(), Path::new(&body.project))
        .await
        .map_err(|e| failed("Initialize the repository", &e))?;
    Ok(reply::done())
}

/// One write named in the path. It runs to its end whether or not the reader
/// stays.
pub async fn write(app: &Arc<App>, mut req: Req, op: String) -> Result<Reply, Reply> {
    let body: Action = req.json().await?;
    let cancel = CancellationToken::new();
    let repo = open(app, &cancel, &body.project).await?;
    let mut out = Obj::new().put("ok", &true);
    let paths = &body.paths;
    let (what, result) = match op.as_str() {
        "stage" => ("Stage", repo.stage(&cancel, paths).await),
        "unstage" => ("Unstage", repo.unstage(&cancel, paths).await),
        "discard" => ("Discard", repo.discard(&cancel, paths).await),
        "hunk" => {
            let Some(h) = &body.hunk else {
                return Err(reply::error(
                    StatusCode::BAD_REQUEST,
                    "Name the hunk to change",
                ));
            };
            let hunk = protocol::GitHunkRef {
                path: h.path.clone(),
                staged: h.staged,
                old_start: h.old_start,
                old_lines: h.old_lines,
                new_start: h.new_start,
                new_lines: h.new_lines,
            };
            let applied = match body.action.parse::<HunkAction>() {
                Ok(action) => repo.apply_hunk(&cancel, &hunk, action).await,
                Err(e) => Err(e),
            };
            if applied == Err(Error::HunkMoved) {
                return Err(reply::error(
                    StatusCode::CONFLICT,
                    "That hunk has changed since it was shown: look again and retry",
                ));
            }
            ("Change the hunk", applied)
        }
        "commit" => {
            let commit = Commit {
                message: body.message.clone(),
                amend: body.amend,
                all: body.all,
            };
            let made = repo.commit(&cancel, &commit).await;
            if let Ok(hash) = &made {
                out.set("hash", hash);
                // The commit stands: only the push is reported.
                if body.push
                    && let Err(e) = repo.push(&cancel).await
                {
                    let text = format!("Committed {hash}, but the push failed: {}", said(&e));
                    out.set("push_error", &text);
                }
            }
            ("Commit", made.map(drop))
        }
        "undo" => ("Undo the commit", repo.undo(&cancel).await),
        "fetch" => ("Fetch", repo.fetch(&cancel).await),
        "pull" => ("Pull", repo.pull(&cancel).await),
        "push" => ("Push", repo.push(&cancel).await),
        "stash" => ("Stash", repo.stash(&cancel, "").await),
        "checkout" => {
            let checkout = Checkout {
                branch: body.branch.clone(),
                create: body.create,
                start: body.start.clone(),
                stash: body.stash,
            };
            ("Switch branch", repo.checkout(&cancel, &checkout).await)
        }
        other => {
            return Err(reply::error(
                StatusCode::NOT_FOUND,
                format!("No git action named {}", gostd::quote(other)),
            ));
        }
    };
    result.map_err(|e| failed(what, &e))?;
    Ok(reply::ok(&out))
}

/// A commit message for what would be committed: the staged changes, or every
/// change when nothing is staged.
pub async fn draft(app: &Arc<App>, req: Req, id: String) -> Result<Reply, Reply> {
    let asked = id.clone();
    let session = app.blocking(move |app| app.engine.get(&asked)).await;
    let session = session.map_err(|_| {
        reply::error(
            StatusCode::NOT_FOUND,
            "No session with that id: it may have been deleted",
        )
    })?;
    let cancel = req.gone.child_token();
    let _done = cancel.clone().drop_guard();
    let repo = open(app, &cancel, &session.project).await?;
    let staged = repo.has_staged(&cancel).await;
    let patch = repo.patch(&cancel, staged).await;
    let patch = patch.map_err(|e| failed("Build the diff", &e))?;
    if gostd::text::trim(&patch).is_empty() {
        return Err(reply::error(
            StatusCode::CONFLICT,
            "There is nothing to commit",
        ));
    }
    let recent = repo.subjects(&cancel, 10).await;
    let drafted = app
        .engine
        .draft_commit(&cancel, &session.id, &patch, &recent)
        .await;
    let (summary, text) = drafted.map_err(|e| reply::engine_error(&e))?;
    Ok(reply::ok(
        &Obj::new().put("summary", &summary).put("body", &text),
    ))
}
