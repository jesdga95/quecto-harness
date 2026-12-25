//! Files attached to a message and pictures returned by a tool: what is kept,
//! what the model server is sent and what it refuses.

use crate::error as err;
use crate::session::Session;
use crate::{Engine, Error, Event, MAX_ATTACHMENTS};
use llm::{Features, Part};
use std::time::Duration;
use store::{Attachment, Entry};

/// Bounds the read that asks the model server what it takes, which runs inside
/// the request that sends the message.
const MEDIA_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// What the server takes beyond text and images. `unsure` is set when the
/// model's own features could not be read and another model's take documents or
/// video: the file is then sent and a refusal is the answer.
#[derive(Default)]
struct Readable {
    features: Features,
    unsure: bool,
}

impl Readable {
    fn takes(&self, path: &str, kind: &str) -> Result<(), Error> {
        if self.unsure {
            return Ok(());
        }
        let refusal = match kind {
            "document" if !self.features.documents => "the model server does not read documents",
            "video" if !self.features.video => "the model does not read video on this server",
            _ => return Ok(()),
        };
        Err(err::invalid(format!("Attach {path}: {refusal}")))
    }
}

fn base(path: &str) -> String {
    gostd::path::base(path).to_string()
}

/// The type read off the bytes, so the data URI says what the file is.
fn mime_of(raw: &[u8]) -> &'static str {
    let kind = tools::content_type(&raw[..raw.len().min(512)]);
    kind.split(';').next().unwrap_or(kind)
}

/// The part an attachment travels as. None is one not sent: a kind the server
/// does not read, or a file it refused.
pub(crate) fn media_part(a: &Attachment, raw: &[u8], f: Features) -> Option<Part> {
    if !a.refused.is_empty() {
        return None;
    }
    match a.kind.as_str() {
        "image" => Some(Part::image(mime_of(raw), raw)),
        "document" if f.documents => Some(Part::document(&base(&a.path), &a.mime, raw)),
        "video" if f.video => Some(Part::video(&a.mime, raw)),
        _ => None,
    }
}

/// Why an attachment that has no part was left out.
pub(crate) fn not_sent_reason(a: &Attachment, f: Features) -> &str {
    if !a.refused.is_empty() {
        return &a.refused;
    }
    match a.kind.as_str() {
        "document" if !f.documents => "the model server does not read documents",
        "video" if !f.video => "the model does not read video on this server",
        _ => "the file is no longer stored",
    }
}

/// Whether a reply has landed after entry `i`, so a request carrying it was
/// taken.
fn answered_since(entries: &[Entry], i: usize) -> bool {
    entries.iter().skip(i + 1).any(|e| e.kind == "assistant")
}

impl Engine {
    /// Asks what the session's model takes. A prepared session knows. Otherwise
    /// the model is read without loading it, and failing that the server.
    fn readable_by(&self, s: &Session) -> Readable {
        let (prepared, features, agent) = {
            let inner = s.lock();
            (inner.prepared, inner.features, inner.doc.agent.clone())
        };
        if prepared {
            return Readable {
                features,
                unsure: false,
            };
        }
        let a = if s.parent.is_empty() {
            self.active().ok()
        } else {
            self.cfg.config().agent_by_id(&agent).cloned()
        };
        let Some(a) = a else {
            return Readable::default();
        };
        let back = self.backends.for_agent(&a);
        let (cancel, _timer) = self.timed(&self.shutdown, MEDIA_READ_TIMEOUT);
        self.handle.block_on(async {
            if let Ok(p) = back.props(&cancel, &a.model).await {
                return Readable {
                    features: p.features,
                    unsure: false,
                };
            }
            match back.props(&cancel, "").await {
                Ok(p) => Readable {
                    unsure: p.model != a.model && (p.features.documents || p.features.video),
                    features: p.features,
                },
                Err(_) => Readable::default(),
            }
        })
    }

    /// Reads every attached file, so the message is sent with all of them or
    /// not at all. Text is kept with the entry, anything else in the file store.
    pub(crate) fn read_attachments(
        &self,
        s: &Session,
        paths: &[String],
    ) -> Result<Vec<Attachment>, Error> {
        if paths.len() > MAX_ATTACHMENTS {
            return Err(err::invalid(format!(
                "Attach {} files: at most {MAX_ATTACHMENTS} fit in one message",
                paths.len()
            )));
        }
        let mut server = None;
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let read = tools::read_attachment(path).map_err(err::invalid)?;
            let kind = read.kind.as_str().to_owned();
            if kind == "document" || kind == "video" {
                server
                    .get_or_insert_with(|| self.readable_by(s))
                    .takes(path, &kind)?;
            }
            let mut a = Attachment {
                path: path.clone(),
                mime: read.mime.to_string(),
                bytes: read.bytes as i64,
                content: read.content,
                kind,
                ..Attachment::default()
            };
            if a.kind != "text" {
                let (id, size) = self
                    .files
                    .put(path)
                    .map_err(|e| err::invalid(e.to_string()))?;
                a.file = id;
                a.bytes = size;
                a.content.clear();
            }
            out.push(a);
        }
        Ok(out)
    }

    /// Marks the documents and videos of the newest message that a refusal
    /// names, so the next request goes without them. A refusal of the first
    /// request to carry it that names none marks them all.
    pub(crate) fn refuse_media(&self, s: &Session, e: &llm::Error) -> bool {
        let reason = e.reason();
        if reason.is_empty() {
            return false;
        }
        let marked = {
            let mut inner = s.lock();
            let Some(i) = inner.last_user_entry() else {
                return false;
            };
            let answered = answered_since(&inner.doc.entries, i);
            let attached = &mut inner.doc.entries[i].attachments;
            let pending = |a: &Attachment| {
                a.refused.is_empty() && (a.kind == "document" || a.kind == "video")
            };
            let named = |a: &Attachment| {
                reason.contains(&base(&a.path))
                    || (a.kind == "video" && reason.to_lowercase().contains("video"))
            };
            let any_named = attached.iter().any(|a| pending(a) && named(a));
            if !any_named && answered {
                return false;
            }
            let mut marked = false;
            for a in attached.iter_mut() {
                if pending(a) && (!any_named || named(a)) {
                    a.refused.clone_from(&reason);
                    marked = true;
                }
            }
            marked
        };
        if marked {
            self.save(s);
            self.publish(&s.id, Event::new("resync"));
        }
        marked
    }

    /// Takes the pictures off the results after the last reply, which the
    /// refused request was the first to carry, and says why in each result.
    pub(crate) fn refuse_images(&self, s: &Session, e: &llm::Error) -> bool {
        let mut dropped = Vec::new();
        {
            let mut inner = s.lock();
            for entry in inner.doc.entries.iter_mut().rev() {
                if entry.kind == "assistant" {
                    break;
                }
                if entry.kind != "tool" || entry.attachments.is_empty() {
                    continue;
                }
                entry.content = format!("{} was not sent: {e}", entry.attachments[0].path);
                dropped.extend(entry.attachments.drain(..).map(|a| a.file));
                entry.meta = crate::session::meta([("error", true.into())]);
            }
        }
        if dropped.is_empty() {
            return false;
        }
        for id in dropped {
            let _ = self.files.remove(&id);
        }
        self.save(s);
        self.publish(&s.id, Event::new("resync"));
        true
    }
}
