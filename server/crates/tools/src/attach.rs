//! Files a person attaches to a message.

use crate::bytes::{into_text, looks_binary};
use crate::sniff;
use gostd::path::{clean, ext, is_abs};
use protocol::AttachmentKind;
use std::fs::{self, File};
use std::io::Read;

/// Caps on what one message may carry. Text is put into the prompt, so it is
/// held small; the model server resizes an image. A document and a video are
/// sent whole on every turn.
pub const MAX_ATTACHMENT: u64 = 256 << 10;
pub const MAX_IMAGE: u64 = 6 << 20;
pub const MAX_DOCUMENT: u64 = 64 << 20;
pub const MAX_VIDEO: u64 = 256 << 20;

/// One file the user picked. The content is filled for text; anything else is
/// left on disk for the caller to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    pub kind: AttachmentKind,
    pub mime: &'static str,
    pub content: String,
    pub bytes: u64,
}

/// Reads a file the user attached. It is not held to a project root: the user
/// chose it in the host's own dialog.
pub fn read_attachment(path: &str) -> Result<Attached, String> {
    let fail = |why: String| Err(format!("attach {path}: {why}"));
    if !is_abs(path) {
        return fail("the path is not absolute".to_owned());
    }
    let clean = clean(path);
    let Ok(info) = fs::metadata(&clean) else {
        return fail("no such file, or it cannot be read".to_owned());
    };
    if info.is_dir() {
        return fail("that is a folder".to_owned());
    }
    let bytes = info.len();
    if bytes == 0 {
        return fail("the file is empty".to_owned());
    }
    let Ok(file) = File::open(&clean) else {
        return fail("check the permissions on the file".to_owned());
    };
    let mut head = Vec::new();
    if let Err(e) = file.take(512).read_to_end(&mut head) {
        return fail(gostd::op_error("read", &clean, &e));
    }
    let as_is = |kind, mime| Attached {
        kind,
        mime,
        content: String::new(),
        bytes,
    };

    let mime = sniff::mime(&head);
    if sniff::image_name(mime).is_some() {
        if bytes > MAX_IMAGE {
            let (mb, limit) = (bytes >> 20, MAX_IMAGE >> 20);
            return fail(format!("the image is {mb} mb, the limit is {limit} mb"));
        }
        return Ok(as_is(AttachmentKind::Image, mime));
    }
    if let Some((kind, mime)) = media(&clean, &head) {
        let limit = if kind == AttachmentKind::Video {
            MAX_VIDEO
        } else {
            MAX_DOCUMENT
        };
        if bytes > limit {
            let (mb, limit) = (bytes >> 20, limit >> 20);
            return fail(format!("the file is {mb} mb, the limit is {limit} mb"));
        }
        return Ok(as_is(kind, mime));
    }
    if bytes > MAX_ATTACHMENT {
        let (kb, limit) = (bytes / 1024, MAX_ATTACHMENT / 1024);
        return fail(format!("the file is {kb} kb, the limit is {limit} kb"));
    }
    if looks_binary(&head) {
        return fail("that is neither text nor an image the model can read".to_owned());
    }
    let Ok(raw) = fs::read(&clean) else {
        return fail("check the permissions on the file".to_owned());
    };
    Ok(Attached {
        kind: AttachmentKind::Text,
        mime: "text/plain",
        bytes: raw.len() as u64,
        content: into_text(raw),
    })
}

/// A document or a video, and the type it is sent as. The extension names the
/// format and the first bytes confirm it.
fn media(path: &str, head: &[u8]) -> Option<(AttachmentKind, &'static str)> {
    let ext = ext(path).to_lowercase();
    let office = |kind| (&b"PK\x03\x04"[..], kind);
    let document = match ext.as_str() {
        ".pdf" => Some((&b"%PDF-"[..], "application/pdf")),
        ".docx" => Some(office(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        )),
        ".pptx" => Some(office(
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        )),
        ".xlsx" => Some(office(
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        )),
        _ => None,
    };
    if let Some((start, mime)) = document {
        return head
            .starts_with(start)
            .then_some((AttachmentKind::Document, mime));
    }
    let mime = match ext.as_str() {
        ".mp4" | ".m4v" => "video/mp4",
        ".mov" => "video/quicktime",
        ".mkv" => "video/x-matroska",
        ".webm" => "video/webm",
        _ => return None,
    };
    // Older QuickTime files put the movie or its data ahead of the type box.
    let boxed = matches!(
        head.get(4..8),
        Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip")
    );
    let matroska = head.starts_with(b"\x1a\x45\xdf\xa3");
    (boxed || matroska).then_some((AttachmentKind::Video, mime))
}
