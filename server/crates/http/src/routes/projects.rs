//! The project list, its command rules and its file names.

use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use hyper::StatusCode;
use std::sync::Arc;

body! {
    struct OnePath("", "struct { Path string \"json:\\\"path\\\"\" }") {
        path: String => "path",
    }
    struct Paths("", "struct { Paths []string \"json:\\\"paths\\\"\" }") {
        paths: Vec<String> => "paths",
    }
    struct Rule("", "struct { Project string \"json:\\\"project\\\"\"; Prefix string \"json:\\\"prefix\\\"\" }") {
        project: String => "project",
        prefix: String => "prefix",
    }
}

fn listed(projects: &[String]) -> Reply {
    reply::ok(&Obj::new().put("projects", projects))
}

pub async fn add(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: OnePath = req.json().await?;
    Ok(app
        .blocking(move |app| match app.cfg.add_project(&body.path) {
            Ok(cfg) => listed(&cfg.projects),
            Err(e) => {
                let text = e.to_string();
                let status = if text.contains("already in the project list") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                };
                reply::error(status, text)
            }
        })
        .await)
}

/// A project that is gone takes its sessions with it. A running one is kept.
pub async fn remove(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: OnePath = req.json().await?;
    Ok(app
        .blocking(move |app| {
            let (mut removed, mut busy) = (0, 0);
            for summary in app.sessions.list(&body.path) {
                match app.engine.delete(&summary.id) {
                    Ok(()) => removed += 1,
                    Err(_) => busy += 1,
                }
            }
            let cfg = match app.cfg.remove_project(&body.path) {
                Ok(cfg) => cfg,
                Err(e) => return reply::error(StatusCode::BAD_REQUEST, e.to_string()),
            };
            let mut out = Obj::new()
                .put("projects", &cfg.projects)
                .put("sessions_deleted", &removed);
            if busy > 0 {
                out.set("note", "A session is still running and was kept");
            }
            reply::ok(&out)
        })
        .await)
}

pub async fn reorder(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Paths = req.json().await?;
    Ok(app
        .blocking(move |app| match app.cfg.reorder_projects(&body.paths) {
            Ok(cfg) => listed(&cfg.projects),
            Err(e) => reply::error(StatusCode::BAD_REQUEST, e.to_string()),
        })
        .await)
}

fn rules(app: &App, project: &str) -> Reply {
    reply::ok(
        &Obj::new()
            .put("project", project)
            .put("prefixes", &app.cfg.allowlist(project)),
    )
}

pub async fn allowlist(app: &Arc<App>, req: Req) -> Reply {
    let project = req.query("project");
    app.blocking(move |app| rules(app, &project)).await
}

pub async fn remove_rule(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Rule = req.json().await?;
    Ok(app
        .blocking(
            move |app| match app.cfg.remove_allow(&body.project, &body.prefix) {
                Ok(()) => rules(app, &body.project),
                Err(e) => reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            },
        )
        .await)
}

/// Finds files by name. It takes the project, since the message that mentions
/// a file may be the one that creates the session.
pub async fn files(app: &Arc<App>, req: Req) -> Reply {
    let (project, query) = (req.query("project"), req.query("q"));
    app.blocking(move |app| {
        if !app.cfg.has_project(&project) {
            return reply::error(
                StatusCode::NOT_FOUND,
                "No project at that path: add it first",
            );
        }
        match tools::find_files(&project, &query, 30) {
            Ok(files) => reply::ok(&Obj::new().put("files", &files)),
            Err(e) => reply::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("List the project files: {e}"),
            ),
        }
    })
    .await
}
