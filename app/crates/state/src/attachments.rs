//! How an attachment is drawn.

use client::protocol::AttachmentKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Video,
    Pdf,
    Markdown,
    Text,
    Other,
}

fn ends(path: &str, list: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| list.split(' ').any(|e| e == ext))
}

/// The harness's kind once it has read the file; before that the name decides.
pub fn preview_kind(path: &str, kind: Option<&AttachmentKind>) -> PreviewKind {
    if kind == Some(&AttachmentKind::Image)
        || (kind.is_none() && ends(path, "png jpg jpeg gif webp"))
    {
        PreviewKind::Image
    } else if kind == Some(&AttachmentKind::Video)
        || (kind.is_none() && ends(path, "mp4 m4v mov mkv webm"))
    {
        PreviewKind::Video
    } else if ends(path, "pdf") && kind != Some(&AttachmentKind::Text) {
        PreviewKind::Pdf
    } else if kind == Some(&AttachmentKind::Document)
        || ends(path, "docx pptx xlsx zip gz tar bin exe dmg iso")
    {
        PreviewKind::Other
    } else if ends(path, "md markdown mdx") {
        PreviewKind::Markdown
    } else {
        PreviewKind::Text
    }
}

/// The start of a text file, as much as a tile has room for.
pub fn sheet_text(text: &str) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > 1600 {
            return &text[..at];
        }
    }
    text
}

/// What the composer draws before the harness has read the file.
pub fn looks_like_image(path: &str) -> bool {
    ends(path, "png jpg jpeg gif webp")
}
