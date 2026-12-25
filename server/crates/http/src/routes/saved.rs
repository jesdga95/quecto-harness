//! The notes kept between sessions, and the scheduled prompts.

use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use engine_api::TurnState;
use hyper::StatusCode;
use routines::{Routine, Run};
use std::sync::Arc;

body! {
    struct Memory("", "struct { Base []string \"json:\\\"base\\\"\"; Notes []string \"json:\\\"notes\\\"\" }") {
        base: Vec<String> => "base",
        notes: Vec<String> => "notes",
        replace: bool => "replace",
    }
    struct RoutineBody("Routine", "routines.Routine") {
        name: String => "name",
        project: String => "project",
        prompt: String => "prompt",
        repeat: String => "repeat",
        time: String => "time",
        day: i64 => "day",
        date: String => "date",
        zone: String => "zone",
        mode: String => "mode",
        enabled: bool => "enabled",
        catch_up: bool => "catch_up",
    }
}

/// A file that cannot be read answers no notes and says why, so Settings can
/// offer to replace it. One that is not a file is an error.
pub async fn notes(app: &Arc<App>) -> Reply {
    app.blocking(|app| match app.cfg.memory() {
        Ok(notes) => reply::ok(&Obj::new().put("notes", &notes)),
        Err(e @ config::Error::MemoryNotFile(_)) => {
            reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
        }
        Err(e) => reply::ok(
            &Obj::new()
                .put("notes", &[(); 0])
                .put("problem", &e.to_string()),
        ),
    })
    .await
}

/// Replaces the notes. `base` is what the caller edited from, and `replace`
/// writes over a file that could not be read.
pub async fn put_notes(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Memory = req.json().await?;
    Ok(app
        .blocking(move |app| {
            let saved = if body.replace {
                app.cfg.replace_memory(&body.notes)
            } else {
                app.cfg.set_memory(&body.base, &body.notes)
            };
            match saved {
                Ok(notes) => reply::ok(&Obj::new().put("notes", &notes)),
                Err(e) => {
                    let status = if e == config::Error::MemoryChanged {
                        StatusCode::CONFLICT
                    } else {
                        StatusCode::BAD_REQUEST
                    };
                    reply::error(status, e.to_string())
                }
            }
        })
        .await)
}

/// A routine with whether each of its runs still has a turn.
fn row(app: &App, mut routine: Routine) -> String {
    let runs: Vec<String> = std::mem::take(&mut routine.runs)
        .iter()
        .map(|run: &Run| {
            let state = match app.engine.live_state(&run.session) {
                TurnState::Idle => "",
                TurnState::Deciding => "waiting",
                _ => "running",
            };
            let text = gojson::to_string(run).unwrap_or_default();
            format!("{},\"state\":\"{state}\"}}", &text[..text.len() - 1])
        })
        .collect();
    let text = gojson::to_string(&routine).unwrap_or_default();
    format!(
        "{},\"runs\":[{}]}}",
        &text[..text.len() - 1],
        runs.join(",")
    )
}

fn listed(app: &App) -> Reply {
    let rows: Vec<Box<serde_json::value::RawValue>> = app
        .routines
        .list()
        .into_iter()
        .filter_map(|r| serde_json::value::RawValue::from_string(row(app, r)).ok())
        .collect();
    reply::ok(&Obj::new().put("routines", &rows))
}

fn failed(e: &routines::Error) -> Reply {
    let status = if *e == routines::Error::NotFound {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    reply::error(status, e.to_string())
}

pub async fn list(app: &Arc<App>) -> Reply {
    app.blocking(|app| listed(app)).await
}

/// Creates a routine, or replaces the one the path names.
pub async fn save(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    let body: RoutineBody = req.json().await?;
    Ok(app
        .blocking(move |app| {
            if !app.cfg.has_project(&body.project) {
                return reply::error(StatusCode::BAD_REQUEST, "Choose a project for the routine");
            }
            let routine = Routine {
                id,
                name: body.name,
                project: body.project,
                prompt: body.prompt,
                repeat: body.repeat,
                time: body.time,
                day: body.day,
                date: body.date,
                zone: body.zone,
                mode: config::Mode::from(body.mode.as_str()),
                enabled: body.enabled,
                catch_up: body.catch_up,
                ..Routine::default()
            };
            match app.routines.save(routine) {
                Ok(saved) => reply::ok(&Obj::new().put("id", &saved.id)),
                Err(e) => failed(&e),
            }
        })
        .await)
}

pub async fn remove(app: &Arc<App>, id: String) -> Reply {
    app.blocking(move |app| match app.routines.delete(&id) {
        Ok(()) => listed(app),
        Err(e) => failed(&e),
    })
    .await
}

pub async fn run(app: &Arc<App>, id: String) -> Reply {
    app.blocking(
        move |app| match app.routines.run_now(&id, app.runner.as_ref()) {
            Ok(run) => reply::ok(&run),
            Err(e) => failed(&e),
        },
    )
    .await
}
