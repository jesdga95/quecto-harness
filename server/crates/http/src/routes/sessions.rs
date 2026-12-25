//! Sessions and what a turn takes from a page: messages, the queue, decisions
//! and answers.

use super::state::within;
use crate::App;
use crate::body::body;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use config::{Effort, Mode, WorkMode};
use engine_api::{Answer, Class, Error, SessionRef, Steer, TurnState};
use hyper::StatusCode;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The most process output a page is sent.
const OUTPUT_LIMIT: usize = 1 << 20;
const NO_SESSION: &str = "No session with that id: it may have been deleted";
const NO_QUESTION: &str = "That question is no longer open: the turn moved on";

body! {
    struct Create("", "struct { Project string \"json:\\\"project\\\"\" }") {
        project: String => "project",
    }
    struct Title("", "struct { Title string \"json:\\\"title\\\"\" }") {
        title: String => "title",
    }
    struct ModeBody("", "struct { Mode string \"json:\\\"mode\\\"\" }") {
        mode: String => "mode",
    }
    struct EffortBody("", "struct { Effort string \"json:\\\"effort\\\"\" }") {
        effort: String => "effort",
    }
    struct Permissions("", "struct { Permissions string \"json:\\\"permissions\\\"\" }") {
        permissions: String => "permissions",
    }
    struct Message("", "struct { Text string \"json:\\\"text\\\"\" }") {
        text: String => "text",
        attachments: Vec<String> => "attachments",
        mode: String => "mode",
        effort: Option<String> => "effort",
    }
    struct Resend("", "struct { Seq int \"json:\\\"seq\\\"\"; Text *string \"json:\\\"text\\\"\" }") {
        seq: i64 => "seq",
        text: Option<String> => "text",
    }
    struct Text("", "struct { Text string \"json:\\\"text\\\"\" }") {
        text: String => "text",
    }
    struct Verdict("", "struct { Decision string \"json:\\\"decision\\\"\" }") {
        decision: String => "decision",
        prefix: String => "prefix",
        reason: String => "reason",
    }
    struct AnswerBody("", "struct { Options []int \"json:\\\"options\\\"\"; Text string \"json:\\\"text\\\"\" }") {
        options: Vec<i64> => "options",
        text: String => "text",
    }
}

fn state_name(state: &TurnState) -> &str {
    state.as_str()
}

/// Runs a handler on a session that exists, on a blocking thread.
async fn on_session(
    app: &Arc<App>,
    id: String,
    f: impl FnOnce(&App, &SessionRef) -> Reply + Send + 'static,
) -> Reply {
    app.blocking(move |app| match app.engine.get(&id) {
        Ok(session) => f(app, &session),
        Err(_) => reply::error(StatusCode::NOT_FOUND, NO_SESSION),
    })
    .await
}

/// Refuses a session that does not exist before the body is read.
async fn session(app: &Arc<App>, id: &str) -> Result<SessionRef, Reply> {
    let id = id.to_owned();
    app.blocking(move |app| app.engine.get(&id))
        .await
        .map_err(|_| reply::error(StatusCode::NOT_FOUND, NO_SESSION))
}

fn reply_of(result: Result<Reply, Error>) -> Reply {
    result.unwrap_or_else(|e| reply::engine_error(&e))
}

pub async fn list(app: &Arc<App>, req: Req) -> Reply {
    let project = req.query("project");
    app.blocking(move |app| {
        Obj::new()
            .put("sessions", &app.sessions.list(&project))
            .reply()
    })
    .await
}

pub async fn create(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let body: Create = req.json().await?;
    Ok(app
        .blocking(move |app| match app.engine.create(&body.project) {
            Ok((doc, state)) => reply::ok(
                &Obj::new()
                    .put("id", &doc.id)
                    .put("project", &doc.project)
                    .put("model", &doc.model)
                    .put("title", &doc.title)
                    .put("created", &doc.created)
                    .put("updated", &doc.updated)
                    .put("messages", &0)
                    .put("bytes", &0)
                    .put("state", state_name(&state)),
            ),
            Err(e) => reply::error(StatusCode::BAD_REQUEST, e.message),
        })
        .await)
}

/// The subagent runs a session launched.
fn children(app: &App, id: &str) -> Vec<Obj> {
    let cfg = app.cfg.config();
    app.sessions
        .children(id)
        .into_iter()
        .map(|k| {
            let name = cfg.agent_by_id(&k.agent).map_or("", |a| &a.name);
            // A working run's context moves with every request.
            let state = app.engine.live_state(&k.id);
            let mut fill = k.fill;
            if state != TurnState::Idle
                && let Some(live) = app.engine.live_fill(&k.id)
            {
                fill = live;
            }
            let mut row = Obj::new()
                .put("id", &k.id)
                .put("title", &k.title)
                .put("agent", name)
                .put("state", state_name(&state));
            if fill > 0 {
                row.set("fill", &fill);
            }
            row
        })
        .collect()
}

fn steers_json(held: &[Steer]) -> Vec<Obj> {
    held.iter()
        .map(|s| {
            Obj::new()
                .put("id", &s.id)
                .put("text", &s.text)
                .put("from", &s.from)
                .put("attachments", &attachments(&s.attachments))
        })
        .collect()
}

/// What a page needs to draw an attachment, a text file's content included.
fn attachments(held: &[store::Attachment]) -> Vec<Obj> {
    held.iter()
        .map(|a| {
            let mut out = Obj::new()
                .put("path", &a.path)
                .put("kind", &a.kind)
                .put("bytes", &a.bytes)
                .put("file", &a.file);
            if !a.content.is_empty() {
                out.set("content", &a.content);
            }
            if !a.refused.is_empty() {
                out.set("refused", &a.refused);
            }
            out
        })
        .collect()
}

pub async fn get(app: &Arc<App>, id: String) -> Reply {
    app.blocking(move |app| {
        let Ok(session) = app.engine.open(&id) else {
            return reply::error(StatusCode::NOT_FOUND, NO_SESSION);
        };
        let mark = || engine_api::Publisher::mark(&app.hub, &session.id);
        let view = match app.engine.view(&session.id, &mark) {
            Ok(view) => view,
            Err(e) => return reply::engine_error(&e),
        };
        let mut doc = view.doc;
        // The override stands in for what the model server reported, and a
        // window neither named is zero.
        let cfg = app.cfg.config();
        let (n_ctx, source) = match cfg.agent_by_id(&doc.agent) {
            Some(a) => a.window(doc.n_ctx, &doc.n_ctx_source),
            None => config::Agent::default().window(doc.n_ctx, &doc.n_ctx_source),
        };
        // A row matches a tool's own output, so the note the model reads under
        // it stays out, as does the record only the model server reads.
        for entry in doc.entries.iter_mut() {
            entry.todo_note.clear();
            entry.replay = gostd::Raw::default();
        }
        doc.entries.1 = true;
        let mut out = Obj::new()
            .put("id", &doc.id)
            .put("project", &doc.project)
            .put("model", &doc.model)
            .put("parent", &doc.parent)
            .put("updated", &doc.updated)
            .put("mode", doc.mode.as_str())
            .put("effort", doc.effort.as_str())
            .put("routine_mode", doc.routine_mode.as_str())
            .put("toolset", doc.toolset.as_str())
            .put("tools", &doc.tools)
            .put("plan", &doc.plan)
            .put("draft", &doc.draft)
            .put("children", &children(app, &doc.id))
            .put("steers", &steers_json(&app.engine.steers(&doc.id)))
            .put("state", state_name(&view.state))
            .put("n_ctx", &n_ctx)
            .put("n_ctx_source", source)
            .put("fill", &view.fill)
            .put("compactions", &doc.compactions)
            .put("compactable", &app.engine.compactable(&doc.id))
            .put("pending", &app.perms.pending(&doc.id))
            .put_long("entries", &doc.entries)
            .put("todos", &doc.todos)
            .put("last_seq", &view.seq);
        // The reply still streaming is in no entry yet.
        if let Some(reply) = &view.reply {
            out.set("reply", reply);
        }
        if let Some(q) = app.engine.pending_question(&doc.id) {
            out.set("question", &q);
        }
        if let Some(parts) = app.engine.breakdown(&doc.id) {
            out.set("breakdown", &parts);
        }
        let reply = out.reply();
        // Freeing a long document takes milliseconds the reader need not wait.
        tokio::task::spawn_blocking(move || drop((out, doc)));
        reply
    })
    .await
}

pub async fn processes(app: &Arc<App>, id: String) -> Reply {
    on_session(app, id, |app, s| {
        reply::ok(&Obj::new().put("processes", &app.engine.processes(&s.id)))
    })
    .await
}

/// A process that already went is not an error.
pub async fn stop_process(app: &Arc<App>, id: String, process: String) -> Reply {
    on_session(app, id, move |app, s| {
        reply_of(
            app.engine
                .stop_process(&s.id, &process)
                .map(|()| reply::done()),
        )
    })
    .await
}

pub async fn process_output(app: &Arc<App>, id: String, process: String) -> Reply {
    on_session(app, id, move |app, s| {
        match app.engine.process_output(&s.id, &process, OUTPUT_LIMIT) {
            Some((process, output, truncated)) => reply::ok(
                &Obj::new()
                    .put("process", &process)
                    .put("output", &output)
                    .put("truncated", &truncated),
            ),
            None => reply::error(
                StatusCode::NOT_FOUND,
                "No such process: check the process list",
            ),
        }
    })
    .await
}

/// Moves a waiting bash call to the background, or stops it.
pub async fn shell_action(app: &Arc<App>, id: String, call: String, action: String) -> Reply {
    on_session(app, id, move |app, s| {
        reply_of(
            app.engine
                .shell_action(&s.id, &call, &action)
                .map(|()| reply::done()),
        )
    })
    .await
}

pub async fn rename(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: Title = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        let title: String = gostd::text::trim(&body.title).chars().take(120).collect();
        reply_of(
            app.engine
                .rename(&s.id, &title)
                .map(|()| reply::ok(&Obj::new().put("id", &s.id).put("title", &title))),
        )
    })
    .await)
}

pub async fn mode(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: ModeBody = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        let mode = WorkMode::from(body.mode.as_str());
        reply_of(
            app.engine
                .set_mode(&s.id, mode)
                .map(|()| reply::ok(&Obj::new().put("id", &s.id).put("mode", &body.mode))),
        )
    })
    .await)
}

pub async fn effort(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: EffortBody = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        let effort = Effort::from(body.effort.as_str());
        reply_of(
            app.engine
                .set_effort(&s.id, effort)
                .map(|()| reply::ok(&Obj::new().put("id", &s.id).put("effort", &body.effort))),
        )
    })
    .await)
}

pub async fn permissions(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: Permissions = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        let mode = Mode::from(body.permissions.as_str());
        reply_of(app.engine.set_routine_mode(&s.id, mode).map(|()| {
            reply::ok(
                &Obj::new()
                    .put("id", &s.id)
                    .put("permissions", &body.permissions),
            )
        }))
    })
    .await)
}

pub async fn delete(app: &Arc<App>, id: String) -> Reply {
    on_session(app, id, |app, s| {
        reply_of(app.engine.delete(&s.id).map(|()| {
            engine_api::Publisher::drop_session(&app.hub, &s.id);
            reply::empty(StatusCode::NO_CONTENT)
        }))
    })
    .await
}

/// The message that was just appended.
fn sent_attachments(app: &App, id: &str) -> Vec<Obj> {
    let Ok((doc, _)) = app.engine.snapshot(id) else {
        return Vec::new();
    };
    let last = doc.entries.iter().rev().find(|e| e.kind == "user");
    last.map_or_else(Vec::new, |e| attachments(&e.attachments))
}

pub async fn message(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: Message = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        let send = || {
            if let Some(effort) = &body.effort {
                app.engine
                    .set_effort(&s.id, Effort::from(effort.as_str()))?;
            }
            if !body.mode.is_empty() {
                app.engine
                    .set_mode(&s.id, WorkMode::from(body.mode.as_str()))?;
            }
            let sent = app.engine.send(&s.id, &body.text, &body.attachments)?;
            let state = app.engine.state(&s.id);
            let mut out = Obj::new()
                .put("state", state_name(&state))
                .put("queued", &sent.queued);
            // A queued message answers with the queue as it now stands. A sent
            // one with its number and its attachments under their new ids.
            if sent.queued {
                out.set("steers", &steers_json(&sent.steers));
            } else {
                out.set("seq", &sent.seq);
                out.set("attachments", &sent_attachments(app, &s.id));
            }
            Ok(reply::json(StatusCode::ACCEPTED, &out))
        };
        reply_of(send())
    })
    .await)
}

pub async fn resend(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: Resend = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        reply_of(
            app.engine
                .resend(&s.id, body.seq, body.text.as_deref())
                .map(|seq| {
                    let out = Obj::new().put("state", "preflight").put("seq", &seq);
                    reply::json(StatusCode::ACCEPTED, &out)
                }),
        )
    })
    .await)
}

pub async fn stop(app: &Arc<App>, id: String) -> Reply {
    on_session(app, id, |app, s| {
        reply_of(
            app.engine
                .stop(&s.id)
                .map(|state| reply::ok(&Obj::new().put("state", state_name(&state)))),
        )
    })
    .await
}

/// A reply with nothing left to end answers ok false rather than an error.
pub async fn answer_now(app: &Arc<App>, id: String) -> Result<Reply, Reply> {
    let s = session(app, &id).await?;
    // This changes the turn, so it is not called off with its reader.
    let kept = CancellationToken::new();
    let took = within(&kept, Duration::from_secs(10), async |cancel| {
        app.engine.answer_now(cancel, &s.id).await
    })
    .await;
    Ok(match took {
        Ok(took) => reply::ok(&Obj::new().put("ok", &took)),
        Err(e) if e.class == Class::Model => reply::ok(&Obj::new().put("ok", &false)),
        Err(e) => reply::engine_error(&e),
    })
}

pub async fn compact(app: &Arc<App>, id: String) -> Reply {
    on_session(app, id, |app, s| {
        reply_of(app.engine.compact(&s.id).map(|()| {
            let out = Obj::new().put("state", "compacting");
            reply::json(StatusCode::ACCEPTED, &out)
        }))
    })
    .await
}

fn queue(app: &App, id: &str) -> Obj {
    Obj::new().put("steers", &steers_json(&app.engine.steers(id)))
}

pub async fn edit_steer(
    app: &Arc<App>,
    mut req: Req,
    id: String,
    steer: String,
) -> Result<Reply, Reply> {
    session(app, &id).await?;
    let body: Text = req.json().await?;
    Ok(on_session(app, id, move |app, s| {
        reply_of(
            app.engine
                .edit_steer(&s.id, &steer, &body.text)
                .map(|()| reply::ok(&queue(app, &s.id))),
        )
    })
    .await)
}

pub async fn delete_steer(app: &Arc<App>, id: String, steer: String) -> Reply {
    on_session(app, id, move |app, s| {
        reply_of(app.engine.delete_steer(&s.id, &steer).map(|notice| {
            let mut out = queue(app, &s.id);
            if !notice.is_empty() {
                out.set("notice", &notice);
            }
            reply::ok(&out)
        }))
    })
    .await
}

/// `cut` is false when nothing could be interrupted.
pub async fn send_steer(app: &Arc<App>, id: String, steer: String) -> Reply {
    on_session(app, id, move |app, s| {
        reply_of(
            app.engine
                .send_now(&s.id, &steer)
                .map(|cut| reply::ok(&Obj::new().put("cut", &cut))),
        )
    })
    .await
}

pub async fn decide(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    let body: Verdict = req.json().await?;
    Ok(app
        .blocking(move |app| {
            let refuse = |status, message: String| reply::error(status, message);
            let kind = perms::DecisionKind::from(body.decision.as_str());
            if !matches!(body.decision.as_str(), "once" | "always" | "deny") {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    format!("Decision \"{}\" is not once, always or deny", body.decision),
                );
            }
            let Some(asked) = app.perms.lookup(&id) else {
                return refuse(
                    StatusCode::NOT_FOUND,
                    "That decision is no longer pending: the turn moved on".to_owned(),
                );
            };
            let mut prefix = body.prefix;
            if body.decision == "always" && asked.server.is_empty() {
                if asked.tool != "bash" {
                    return refuse(
                        StatusCode::BAD_REQUEST,
                        "Allow always applies to shell commands and MCP tools only: choose allow once"
                            .to_owned(),
                    );
                }
                let typed = config::normalise_command(&prefix);
                let command = config::normalise_command(&asked.command);
                if typed.is_empty() || !command.starts_with(&typed) {
                    return refuse(
                        StatusCode::BAD_REQUEST,
                        format!(
                            "Prefix \"{prefix}\" does not match the command: edit it or choose allow once"
                        ),
                    );
                }
                prefix = typed;
            }
            let decision = perms::Decision {
                kind,
                prefix,
                reason: body.reason,
                note: String::new(),
            };
            match app.perms.resolve(&id, decision) {
                Ok(()) => reply::done(),
                Err(e) => refuse(StatusCode::NOT_FOUND, e.to_string()),
            }
        })
        .await)
}

/// The answer is checked against what was offered, since the model reads it as
/// the user's choice.
pub async fn answer(app: &Arc<App>, mut req: Req, id: String) -> Result<Reply, Reply> {
    let body: AnswerBody = req.json().await?;
    Ok(app
        .blocking(move |app| {
            let Some(q) = app.engine.open_question(&id) else {
                return reply::error(StatusCode::NOT_FOUND, NO_QUESTION);
            };
            let offered = |i: &i64| usize::try_from(*i).is_ok_and(|i| i < q.options.len());
            let refusal = if !body.options.iter().all(offered) {
                Some("There is no option with that number")
            } else if !q.multi_select && body.options.len() > 1 {
                Some("That question takes one answer")
            } else if body.options.is_empty() && gostd::text::trim(&body.text).is_empty() {
                Some("The answer is empty: choose an option or type one")
            } else {
                None
            };
            if let Some(message) = refusal {
                return reply::error(StatusCode::BAD_REQUEST, message);
            }
            let answer = Answer {
                options: body.options,
                text: body.text,
            };
            match app.engine.answer(&id, answer) {
                Ok(()) => reply::done(),
                Err(e) => reply::error(StatusCode::NOT_FOUND, e.message),
            }
        })
        .await)
}
