//! What a file is, told from its first bytes by the WHATWG sniffing rules.

/// How much of the start decides the type.
const LEN: usize = 512;

/// The media type without its parameters. Unknown bytes are
/// "application/octet-stream".
pub fn mime(data: &[u8]) -> &'static str {
    let full = content_type(data);
    full.split(';').next().unwrap_or(full)
}

/// The media type, with the character set of text.
pub fn content_type(data: &[u8]) -> &'static str {
    let data = &data[..data.len().min(LEN)];
    let space = |b: &u8| matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ');
    let trimmed = &data[data.iter().position(|b| !space(b)).unwrap_or(data.len())..];
    if HTML.iter().any(|tag| opens(trimmed, tag)) {
        return "text/html; charset=utf-8";
    }
    if trimmed.starts_with(b"<?xml") {
        return "text/xml; charset=utf-8";
    }
    let fits = |s: &&Signature| {
        let gap = s.0.len() + s.1;
        data.starts_with(s.0) && data.get(gap..).is_some_and(|rest| rest.starts_with(s.2))
    };
    if let Some(s) = BEFORE_MP4.iter().find(fits) {
        return s.3;
    }
    if is_mp4(data) {
        return "video/mp4";
    }
    if let Some(s) = AFTER_MP4.iter().find(fits) {
        return s.3;
    }
    if trimmed
        .iter()
        .any(|b| matches!(b, 0..=8 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f))
    {
        "application/octet-stream"
    } else {
        "text/plain; charset=utf-8"
    }
}

const HTML: &[&str] = &[
    "<!DOCTYPE HTML",
    "<HTML",
    "<HEAD",
    "<SCRIPT",
    "<IFRAME",
    "<H1",
    "<DIV",
    "<FONT",
    "<TABLE",
    "<A",
    "<STYLE",
    "<TITLE",
    "<B",
    "<BODY",
    "<BR",
    "<P",
    "<!--",
];

/// Whether text opens with a tag in any letter case and then a space or `>`.
fn opens(data: &[u8], tag: &str) -> bool {
    let same = |(want, got): (u8, &u8)| {
        want == if want.is_ascii_uppercase() {
            got & 0xdf
        } else {
            *got
        }
    };
    data.get(tag.len())
        .is_some_and(|b| matches!(b, b' ' | b'>'))
        && tag.bytes().zip(data).all(same)
}

/// The first bytes, a gap of any bytes, the bytes after it, and the type.
type Signature = (&'static [u8], usize, &'static [u8], &'static str);

const BEFORE_MP4: &[Signature] = &[
    (b"%PDF-", 0, b"", "application/pdf"),
    (b"%!PS-Adobe-", 0, b"", "application/postscript"),
    (b"\xfe\xff", 2, b"", "text/plain; charset=utf-16be"),
    (b"\xff\xfe", 2, b"", "text/plain; charset=utf-16le"),
    (b"\xef\xbb\xbf", 1, b"", "text/plain; charset=utf-8"),
    (b"\0\0\x01\0", 0, b"", "image/x-icon"),
    (b"\0\0\x02\0", 0, b"", "image/x-icon"),
    (b"BM", 0, b"", "image/bmp"),
    (b"GIF87a", 0, b"", "image/gif"),
    (b"GIF89a", 0, b"", "image/gif"),
    (b"RIFF", 4, b"WEBPVP", "image/webp"),
    (b"\x89PNG\r\n\x1a\n", 0, b"", "image/png"),
    (b"\xff\xd8\xff", 0, b"", "image/jpeg"),
    (b"FORM", 4, b"AIFF", "audio/aiff"),
    (b"ID3", 0, b"", "audio/mpeg"),
    (b"OggS\0", 0, b"", "application/ogg"),
    (b"MThd\0\0\0\x06", 0, b"", "audio/midi"),
    (b"RIFF", 4, b"AVI ", "video/avi"),
    (b"RIFF", 4, b"WAVE", "audio/wave"),
];

const AFTER_MP4: &[Signature] = &[
    (b"\x1a\x45\xdf\xa3", 0, b"", "video/webm"),
    (b"", 34, b"LP", "application/vnd.ms-fontobject"),
    (b"\0\x01\0\0", 0, b"", "font/ttf"),
    (b"OTTO", 0, b"", "font/otf"),
    (b"ttcf", 0, b"", "font/collection"),
    (b"wOFF", 0, b"", "font/woff"),
    (b"wOF2", 0, b"", "font/woff2"),
    (b"\x1f\x8b\x08", 0, b"", "application/x-gzip"),
    (b"PK\x03\x04", 0, b"", "application/zip"),
    (b"Rar!\x1a\x07\0", 0, b"", "application/x-rar-compressed"),
    (
        b"Rar!\x1a\x07\x01\0",
        0,
        b"",
        "application/x-rar-compressed",
    ),
    (b"\0asm", 0, b"", "application/wasm"),
];

fn is_mp4(data: &[u8]) -> bool {
    let Some(size) = data
        .first_chunk::<4>()
        .map(|b| u32::from_be_bytes(*b) as usize)
    else {
        return false;
    };
    if data.len() < 12 || data.len() < size || size % 4 != 0 || &data[4..8] != b"ftyp" {
        return false;
    }
    // The brands are listed after the type, and the third word is a version.
    let brands = (8..size).step_by(4).filter(|at| *at != 12);
    brands.into_iter().any(|at| data[at..].starts_with(b"mp4"))
}

/// Whether bytes are an image a vision model can read, which decides the size
/// an attachment is held to.
pub fn looks_like_image(data: &[u8]) -> bool {
    image_name(mime(data)).is_some()
}

/// What a result calls each image format a vision model can read.
pub(crate) fn image_name(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("PNG"),
        "image/jpeg" => Some("JPEG"),
        "image/gif" => Some("GIF"),
        "image/webp" => Some("WebP"),
        _ => None,
    }
}
