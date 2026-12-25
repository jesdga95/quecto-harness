//! A tool result as the model reads it.

use crate::CallResult;
use base64::Engine;
use mcp_types::{Image, Rendered};

/// How many pictures one result passes to the model. The rest are named in
/// the text.
pub const MAX_IMAGES: usize = 4;

/// Text and pictures of a result. Structured content is shown only when no
/// block carries text, since a server that sends both puts the same data in
/// each.
pub fn render(r: &CallResult) -> Rendered {
    let mut out = Rendered {
        is_error: r.is_error,
        ..Rendered::default()
    };
    let mut parts = Vec::new();
    let mut has_text = false;
    for b in &r.content {
        match b.kind.as_str() {
            "text" => {
                has_text = true;
                parts.push(b.text.clone());
            }
            "image" => parts.extend(add_image(&mut out, &b.mime_type, &b.data)),
            "audio" => parts.push(format!("[audio, {}, not shown]", or_unknown(&b.mime_type))),
            "resource_link" => parts.push(format!(
                "[resource link: {}]",
                join(&[&b.name, &b.uri, &b.mime_type])
            )),
            "resource" => {
                let Some(res) = &b.resource else { continue };
                let name = join(&[&res.uri, &res.mime_type]);
                if res.text.is_empty() {
                    parts.push(format!("[resource: {name}, binary, not shown]"));
                } else {
                    has_text = true;
                    parts.push(format!("[resource: {name}]\n{}", res.text));
                }
            }
            other => parts.push(format!("[{other} content, not shown]")),
        }
    }
    if !has_text && r.structured.is_some() {
        parts.push(indent(r.structured.get()));
    }
    out.text = parts.join("\n\n");
    if gostd::trim(&out.text).is_empty() && out.images.is_empty() {
        out.text = "(the tool returned nothing)".into();
    }
    out
}

/// Keeps a picture the model can take, or returns the line that stands in for
/// one it does not keep.
fn add_image(out: &mut Rendered, mime: &str, data: &str) -> Option<String> {
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    ) {
        return Some(format!(
            "[image, {}, not shown: the model takes PNG, JPEG, GIF or WebP]",
            or_unknown(mime)
        ));
    }
    if out.images.len() == MAX_IMAGES {
        return Some(format!(
            "[image, {mime}, not shown: a result carries at most {MAX_IMAGES}]"
        ));
    }
    let packed: String = data.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    match base64::engine::general_purpose::STANDARD.decode(packed) {
        Ok(data) if !data.is_empty() => {
            out.images.push(Image {
                mime: mime.to_owned(),
                data,
            });
            None
        }
        _ => Some(format!(
            "[image, {mime}, not shown: the data is not valid base64]"
        )),
    }
}

fn join(fields: &[&str]) -> String {
    let set: Vec<&str> = fields.iter().copied().filter(|f| !f.is_empty()).collect();
    set.join(", ")
}

fn or_unknown(s: &str) -> &str {
    if s.is_empty() { "unknown type" } else { s }
}

/// Valid JSON laid out with two spaces, its tokens as they were written.
fn indent(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    let mut depth = 0usize;
    let (mut in_string, mut escaped) = (false, false);
    // An opened object or list waits for its first member before breaking.
    let mut opened = false;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    for c in raw.chars() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            continue;
        }
        if opened && !matches!(c, '}' | ']') {
            opened = false;
            depth += 1;
            line(&mut out, depth);
        }
        match c {
            '{' | '[' => {
                opened = true;
                out.push(c);
            }
            '}' | ']' => {
                if opened {
                    opened = false;
                } else {
                    depth = depth.saturating_sub(1);
                    line(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            _ => {
                in_string = c == '"';
                out.push(c);
            }
        }
    }
    out
}
