//! Files a page shows or hands over: attachments, pastes, the host's own file
//! dialog, a session's project files and the desktop actions on them.

use crate::App;
use crate::body::{self, body};
use crate::content;
use crate::desktop::PickError;
use crate::reply::{self, Obj, Reply};
use crate::request::Req;
use base64::Engine as _;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use hyper::StatusCode;
use hyper::header;
use protocol::{AttachmentKind, FileKind};
use std::fs::File;
use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;
use tools::ViewError;

/// Bounds a paste, whose bytes arrive base64 encoded and a third larger.
const PASTE_BUDGET: usize = 2 * tools::MAX_IMAGE as usize;
const PICK_LIMIT: Duration = Duration::from_secs(120);
/// How many chosen files the composer can still preview.
const MAX_PICKED: usize = 64;
/// The most text the file panel is sent, and the largest image it is served.
const VIEW_LIMIT: u64 = 1 << 20;
const RAW_LIMIT: u64 = 16 << 20;
const ACTION_LIMIT: Duration = Duration::from_secs(10);
const NO_FILE: &str = "No file with that id: the session may have been deleted";
const NOT_PICKED: &str = "That file was not chosen in the file dialog";
const SANDBOX: &str = "default-src 'none'; sandbox";
const OUTSIDE: &str = "That path is outside the project";

/// Standard base64 with padding, loose about the unused bits of the last
/// character.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

body! {
    struct Paste("", "struct { Name string \"json:\\\"name\\\"\"; Data string \"json:\\\"data\\\"\" }") {
        name: String => "name",
        data: String => "data",
    }
    struct Pick("", "struct { Kind string \"json:\\\"kind\\\"\" }") {
        kind: String => "kind",
    }
}

fn guarded(out: &mut Reply, cache: &str) {
    reply::set(out, header::CACHE_CONTROL, cache);
    reply::set(out, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
}

fn modified(file: &File) -> Option<std::time::SystemTime> {
    file.metadata().and_then(|m| m.modified()).ok()
}

/// An attachment. Its type is read off the bytes, and only an id names it, so
/// nothing here takes a path.
pub async fn attachment(app: &Arc<App>, req: Req, id: String) -> Reply {
    app.blocking(move |app| {
        let opened = app.files.path(&id).ok().and_then(|p| File::open(p).ok());
        let Some(mut file) = opened else {
            return reply::error(StatusCode::NOT_FOUND, NO_FILE);
        };
        let mut head = [0; 512];
        let n = file.read(&mut head).unwrap_or(0);
        let kind = if n == 0 {
            "application/octet-stream"
        } else {
            tools::mime(&head[..n])
        };
        let when = modified(&file);
        let mut out = content::serve(&req, file, kind, when);
        // An id is minted once and never reused.
        guarded(&mut out, "private, max-age=31536000, immutable");
        out
    })
    .await
}

/// Stores bytes the page has no path for and answers with the path.
pub async fn paste(app: &Arc<App>, mut req: Req) -> Result<Reply, Reply> {
    let refuse = |status, message: String| Err(reply::error(status, message));
    let bad = StatusCode::BAD_REQUEST;
    let read = req.bytes(PASTE_BUDGET).await;
    let Ok(sent) = read.and_then(|(raw, whole)| body::decode::<Paste>(&raw, whole)) else {
        return refuse(
            bad,
            "The pasted file did not arrive whole: paste a smaller one".to_owned(),
        );
    };
    let text: String = sent
        .data
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();
    let Ok(data) = BASE64.decode(text) else {
        return refuse(bad, "The pasted file is not encoded as base64".to_owned());
    };
    if data.is_empty() {
        return refuse(bad, "The pasted file is empty".to_owned());
    }
    // Text is inlined into the prompt and held to a smaller limit.
    let limit = if tools::looks_like_image(&data) {
        tools::MAX_IMAGE
    } else {
        tools::MAX_ATTACHMENT
    };
    if data.len() as u64 > limit {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "The pasted file is {} kb, the limit is {} kb",
                data.len() / 1024,
                limit / 1024
            ),
        );
    }
    let name = if gostd::text::trim(&sent.name).is_empty() {
        "Pasted file".to_owned()
    } else {
        sent.name
    };
    Ok(app
        .blocking(move |app| {
            // Pastes only arrive here, so unsent ones are cleared out here.
            app.uploads.prune();
            match app.uploads.save(&name, &data) {
                Ok(path) => reply::ok(&Obj::new().put("path", &path)),
                Err(e) => reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            }
        })
        .await)
}

/// Opens the host's chooser: a folder, or files when the body asks. A
/// dismissed dialog is a null path.
pub async fn pick(app: &Arc<App>, mut req: Req) -> Reply {
    // The body is optional. Anything unreadable opens the folder dialog.
    let kind = req
        .bytes(1 << 10)
        .await
        .ok()
        .and_then(|(raw, whole)| body::decode::<Pick>(&raw, whole).ok())
        .map_or_else(String::new, |p| p.kind);
    let files = kind == "file";
    let cancel = req.gone.child_token();
    let _done = cancel.clone().drop_guard();
    let chosen = tokio::time::timeout(PICK_LIMIT, app.desktop.pick(&cancel, files)).await;
    match chosen.unwrap_or_else(|_| Ok(Vec::new())) {
        Err(e @ PickError::NoDialog) => reply::error(StatusCode::NOT_IMPLEMENTED, e.to_string()),
        Err(e) => reply::error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Ok(paths) if files => {
            app.remember(&paths);
            reply::ok(&Obj::new().put("paths", &paths))
        }
        Ok(paths) => {
            let path = paths.into_iter().next().filter(|p| !p.is_empty());
            reply::ok(&Obj::new().put("path", &path))
        }
    }
}

impl App {
    /// Keeps the files a dialog returned, newest last.
    fn remember(&self, paths: &[String]) {
        let mut picked = self.picked.lock().unwrap_or_else(|e| e.into_inner());
        for path in paths {
            picked.retain(|p| p != path);
            picked.push(path.clone());
        }
        let over = picked.len().saturating_sub(MAX_PICKED);
        picked.drain(..over);
    }
}

/// Serves a file the user chose in the dialog, for the composer to draw. A
/// path the dialog did not return is refused.
pub async fn picked(app: &Arc<App>, req: Req) -> Reply {
    let path = req.query("path");
    let known = app
        .picked
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&path);
    if !known {
        return reply::error(StatusCode::NOT_FOUND, NOT_PICKED);
    }
    app.blocking(move |_| {
        let a = match tools::read_attachment(&path) {
            Ok(a) => a,
            Err(e) => return reply::error(StatusCode::NOT_FOUND, format!("Read the file: {e}")),
        };
        let pdf = a.kind == AttachmentKind::Document && a.mime == "application/pdf";
        let shown = matches!(
            a.kind,
            AttachmentKind::Image | AttachmentKind::Video | AttachmentKind::Text
        );
        if !shown && !pdf {
            return reply::error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Only images, videos, PDFs and text are previewed",
            );
        }
        let Ok(file) = File::open(&path) else {
            return reply::error(
                StatusCode::NOT_FOUND,
                "Read the file: check the permissions on it",
            );
        };
        let kind = if a.kind == AttachmentKind::Text {
            "text/plain; charset=utf-8"
        } else {
            a.mime
        };
        let when = modified(&file);
        let mut out = content::serve(&req, file, kind, when);
        guarded(&mut out, "no-store");
        // A PDF is not drawn in a sandboxed document. Its reader runs apart
        // from this origin.
        if !pdf {
            reply::set(&mut out, header::CONTENT_SECURITY_POLICY, SANDBOX);
        }
        out
    })
    .await
}

/// The project of a session, or the refusal.
async fn project(app: &Arc<App>, id: String) -> Result<String, Reply> {
    app.blocking(move |app| app.engine.get(&id))
        .await
        .map(|s| s.project)
        .map_err(|_| {
            reply::error(
                StatusCode::NOT_FOUND,
                "No session with that id: it may have been deleted",
            )
        })
}

/// The project a file route acts on. A session route names it through the
/// session; a project route takes it in the query, since the panel browses a
/// project before any session exists.
async fn root(app: &Arc<App>, req: &Req, session: Option<String>) -> Result<String, Reply> {
    match session {
        Some(id) => project(app, id).await,
        None => {
            let asked = req.query("project");
            app.blocking(move |app| {
                if app.cfg.has_project(&asked) {
                    Ok(asked)
                } else {
                    Err(reply::error(
                        StatusCode::NOT_FOUND,
                        "No project at that path: add it first",
                    ))
                }
            })
            .await
        }
    }
}

/// One file of the project. Text comes back as JSON. `raw=1` serves the bytes
/// of an image or a video only, since a page or drawing served from this
/// origin would run with the reader's session.
pub async fn view(app: &Arc<App>, req: Req, session: Option<String>) -> Result<Reply, Reply> {
    let root = root(app, &req, session).await?;
    Ok(app
        .blocking(move |_| {
            // Opening a pipe or a device waits for a writer, which may never come.
            if let Ok((abs, rel)) = tools::locate(&root, &req.query("path"))
                && std::fs::metadata(abs).is_ok_and(|m| !m.is_file() && !m.is_dir())
            {
                let message = format!("{rel} is not a regular file");
                return reply::error(StatusCode::BAD_REQUEST, message);
            }
            let v = match tools::view_file(&root, &req.query("path"), VIEW_LIMIT) {
                Ok(v) => v,
                Err(e) => {
                    return match e {
                        ViewError::Outside => reply::error(StatusCode::FORBIDDEN, OUTSIDE),
                        ViewError::Missing(path) => {
                            reply::error(StatusCode::NOT_FOUND, format!("No such file: {path}"))
                        }
                        ViewError::Folder(path) => reply::error(
                            StatusCode::BAD_REQUEST,
                            format!("{path} is a folder, not a file"),
                        ),
                        ViewError::NotFolder(text) | ViewError::Other(text) => {
                            reply::error(StatusCode::INTERNAL_SERVER_ERROR, text)
                        }
                    };
                }
            };
            if req.query("raw") != "1" {
                return reply::ok(
                    &Obj::new()
                        .put("path", &v.path)
                        .put("kind", &v.kind)
                        .put("bytes", &v.bytes)
                        .put("content", &v.content),
                );
            }
            let video = matches!(v.mime, "video/mp4" | "video/webm");
            if v.kind != FileKind::Image && !video {
                return reply::error(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Only images and videos are served as they are",
                );
            }
            if !video && v.bytes > RAW_LIMIT {
                return reply::error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "The image is too large to show",
                );
            }
            let Ok(file) = File::open(&v.abs) else {
                return reply::error(StatusCode::NOT_FOUND, format!("No such file: {}", v.path));
            };
            let when = modified(&file);
            let mut out = content::serve(&req, file, v.mime, when);
            // The file can change under the same address.
            guarded(&mut out, "no-store");
            reply::set(&mut out, header::CONTENT_SECURITY_POLICY, SANDBOX);
            out
        })
        .await)
}

/// One folder of the project.
pub async fn folder(app: &Arc<App>, req: Req, session: Option<String>) -> Result<Reply, Reply> {
    let root = root(app, &req, session).await?;
    let asked = req.query("path");
    Ok(app
        .blocking(move |_| match tools::list_dir(&root, &asked) {
            Ok((path, entries)) => reply::ok(
                &Obj::new()
                    .put("root", &root)
                    .put("path", &path)
                    .put("entries", &entries),
            ),
            Err(ViewError::Outside) => reply::error(StatusCode::FORBIDDEN, OUTSIDE),
            Err(ViewError::Missing(path)) => {
                reply::error(StatusCode::NOT_FOUND, format!("No such folder: {path}"))
            }
            Err(ViewError::NotFolder(path)) => reply::error(
                StatusCode::BAD_REQUEST,
                format!("{path} is a file, not a folder"),
            ),
            Err(ViewError::Folder(text) | ViewError::Other(text)) => {
                reply::error(StatusCode::INTERNAL_SERVER_ERROR, text)
            }
        })
        .await)
}

/// Acts on a path of the project through the desktop of this machine.
pub async fn action(
    app: &Arc<App>,
    req: Req,
    session: Option<String>,
    action: String,
) -> Result<Reply, Reply> {
    let root = root(app, &req, session).await?;
    let refuse = |status, message: String| Err(reply::error(status, message));
    if !matches!(action.as_str(), "reveal" | "copy" | "open") {
        return refuse(
            StatusCode::NOT_FOUND,
            format!("No such file action: {action}"),
        );
    }
    let (abs, rel) = match tools::locate(&root, &req.query("path")) {
        Ok(found) => found,
        Err(ViewError::Outside) => return refuse(StatusCode::FORBIDDEN, OUTSIDE.to_owned()),
        Err(ViewError::Missing(path)) => {
            return refuse(StatusCode::NOT_FOUND, format!("No such file: {path}"));
        }
        Err(ViewError::Folder(e) | ViewError::NotFolder(e) | ViewError::Other(e)) => {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    };
    let Ok(info) = std::fs::metadata(&abs) else {
        return refuse(StatusCode::NOT_FOUND, format!("No such file: {rel}"));
    };
    if action == "copy" && info.is_dir() {
        return refuse(
            StatusCode::BAD_REQUEST,
            format!("{rel} is a folder, not a file"),
        );
    }
    // Opening hands the file to whatever the desktop runs for its type, which
    // for a script is the script itself, so only pages are opened.
    if action == "open" {
        let ext = std::path::Path::new(&abs)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase());
        if info.is_dir() || !matches!(ext.as_deref(), Some("html" | "htm")) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Only an HTML file opens in the browser".to_owned(),
            );
        }
    }
    let cancel = req.gone.child_token();
    let _done = cancel.clone().drop_guard();
    let ran = app.desktop.run(&cancel, &action, &abs, info.is_dir());
    let ran = tokio::time::timeout(ACTION_LIMIT, ran)
        .await
        .unwrap_or_else(|_| Err("The desktop did not answer: it took too long".to_owned()));
    Ok(match ran {
        Ok(()) => reply::empty(StatusCode::NO_CONTENT),
        Err(e) => reply::error(StatusCode::NOT_IMPLEMENTED, e),
    })
}
