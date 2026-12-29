//! The API: which handler a method and path reach.

mod agents;
mod files;
mod git;
mod mcp;
mod projects;
mod saved;
mod sessions;
mod state;

pub use state::Reading;

use crate::App;
use crate::reply::{self, Reply};
use crate::request::Req;
use crate::sse;
use hyper::{Method, StatusCode};
use std::sync::Arc;

fn not_found() -> Reply {
    reply::error(StatusCode::NOT_FOUND, "No such endpoint: check the path")
}

/// Answers a request under /api/.
pub async fn route(app: &Arc<App>, req: Req) -> Reply {
    let segments = req.segments.clone().unwrap_or_default();
    let parts: Vec<&str> = segments.iter().map(String::as_str).collect();
    let Some((&"api", rest)) = parts.split_first() else {
        return not_found();
    };
    // A HEAD is answered as its GET, without the body.
    let method = if req.method == Method::HEAD {
        Method::GET
    } else {
        req.method.clone()
    };
    // A wildcard stands for one segment with something in it.
    if rest.iter().any(|s| s.is_empty()) {
        return not_found();
    }
    let result = dispatch(app, req, method.as_str(), rest).await;
    result.unwrap_or_else(|refused| refused)
}

async fn dispatch(app: &Arc<App>, req: Req, method: &str, path: &[&str]) -> Result<Reply, Reply> {
    let own = str::to_owned;
    Ok(match (method, path) {
        ("GET", ["state"]) => state::state(app, req).await,
        ("GET", ["models"]) => state::models(app, req).await,
        ("GET", ["models", "props"]) => state::props(app, req).await,
        ("GET", ["tools"]) => state::tool_view(app).await,
        ("PUT", ["config"]) => state::put_config(app, req).await?,
        ("PUT", ["search"]) => state::put_search(app, req).await?,
        ("POST", ["search", "probe"]) => state::probe_search(app, req).await?,

        ("POST", ["fs", "pick"]) => files::pick(app, req).await,
        ("GET", ["fs", "picked"]) => files::picked(app, req).await,
        ("POST", ["fs", "paste"]) => files::paste(app, req).await?,
        ("GET", ["files", id]) => files::attachment(app, req, own(id)).await,

        ("POST", ["projects"]) => projects::add(app, req).await?,
        ("PUT", ["projects"]) => projects::reorder(app, req).await?,
        ("DELETE", ["projects"]) => projects::remove(app, req).await?,
        ("GET", ["projects", "files"]) => projects::files(app, req).await,
        ("GET", ["projects", "dir"]) => files::folder(app, req, None).await?,
        ("GET", ["projects", "file"]) => files::view(app, req, None).await?,
        ("POST", ["projects", "files", action]) => {
            files::action(app, req, None, own(action)).await?
        }
        ("GET", ["allowlist"]) => projects::allowlist(app, req).await,
        ("DELETE", ["allowlist"]) => projects::remove_rule(app, req).await?,

        ("GET", ["git"]) => git::status(app, req).await?,
        ("GET", ["git", "log"]) => git::log(app, req).await?,
        ("GET", ["git", "show"]) => git::show(app, req).await?,
        ("GET", ["git", "branches"]) => git::branches(app, req).await?,
        ("GET", ["git", "patch"]) => git::patch(app, req).await?,
        ("POST", ["git", "init"]) => git::init(app, req).await?,
        ("POST", ["git", op]) => git::write(app, req, own(op)).await?,

        ("GET", ["sessions"]) => sessions::list(app, req).await,
        ("POST", ["sessions"]) => sessions::create(app, req).await?,
        ("GET", ["sessions", id]) => sessions::get(app, own(id)).await,
        ("PUT", ["sessions", id]) => sessions::rename(app, req, own(id)).await?,
        ("DELETE", ["sessions", id]) => sessions::delete(app, own(id)).await,
        ("POST", ["sessions", id, "git", "draft"]) => git::draft(app, req, own(id)).await?,
        ("GET", ["sessions", id, "processes"]) => sessions::processes(app, own(id)).await,
        ("POST", ["sessions", id, "processes", p, "stop"]) => {
            sessions::stop_process(app, own(id), own(p)).await
        }
        ("GET", ["sessions", id, "processes", p, "output"]) => {
            sessions::process_output(app, own(id), own(p)).await
        }
        ("POST", ["sessions", id, "calls", call, action]) => {
            sessions::shell_action(app, own(id), own(call), own(action)).await
        }
        ("GET", ["sessions", id, "file"]) => files::view(app, req, Some(own(id))).await?,
        ("GET", ["sessions", id, "dir"]) => files::folder(app, req, Some(own(id))).await?,
        ("POST", ["sessions", id, "files", action]) => {
            files::action(app, req, Some(own(id)), own(action)).await?
        }
        ("PUT", ["sessions", id, "mode"]) => sessions::mode(app, req, own(id)).await?,
        ("PUT", ["sessions", id, "effort"]) => sessions::effort(app, req, own(id)).await?,
        ("PUT", ["sessions", id, "permissions"]) => {
            sessions::permissions(app, req, own(id)).await?
        }
        ("POST", ["sessions", id, "message"]) => sessions::message(app, req, own(id)).await?,
        ("POST", ["sessions", id, "resend"]) => sessions::resend(app, req, own(id)).await?,
        ("POST", ["sessions", id, "stop"]) => sessions::stop(app, own(id)).await,
        ("POST", ["sessions", id, "answer-now"]) => sessions::answer_now(app, own(id)).await?,
        ("PUT", ["sessions", id, "steers", steer]) => {
            sessions::edit_steer(app, req, own(id), own(steer)).await?
        }
        ("DELETE", ["sessions", id, "steers", steer]) => {
            sessions::delete_steer(app, own(id), own(steer)).await
        }
        ("POST", ["sessions", id, "steers", steer, "now"]) => {
            sessions::send_steer(app, own(id), own(steer)).await
        }
        ("POST", ["sessions", id, "compact"]) => sessions::compact(app, own(id)).await,
        ("POST", ["permissions", id]) => sessions::decide(app, req, own(id)).await?,
        ("POST", ["questions", id]) => sessions::answer(app, req, own(id)).await?,

        ("GET", ["agents"]) => agents::list(app).await,
        ("POST", ["agents"]) => agents::create(app, req).await?,
        ("POST", ["agents", "probe"]) => agents::probe(app, req).await?,
        ("PUT", ["agents", id]) => agents::update(app, req, own(id)).await?,
        ("DELETE", ["agents", id]) => agents::remove(app, own(id)).await,
        ("POST", ["agents", id, "select"]) => agents::select(app, own(id)).await,

        ("GET", ["memory"]) => saved::notes(app).await,
        ("PUT", ["memory"]) => saved::put_notes(app, req).await?,
        ("GET", ["routines"]) => saved::list(app).await,
        ("POST", ["routines"]) => saved::save(app, req, String::new()).await?,
        ("PUT", ["routines", id]) => saved::save(app, req, own(id)).await?,
        ("DELETE", ["routines", id]) => saved::remove(app, own(id)).await,
        ("POST", ["routines", id, "run"]) => saved::run(app, own(id)).await,

        ("GET", ["mcp"]) => mcp::list(app).await,
        ("PUT", ["mcp"]) => mcp::save(app, req).await?,
        ("POST", ["mcp", "probe"]) => mcp::probe(app, req).await?,

        ("GET", ["events"]) => sse::events(app, &req),
        ("GET", ["events", "sessions"]) => sse::sessions(app).await,
        _ => not_found(),
    })
}
