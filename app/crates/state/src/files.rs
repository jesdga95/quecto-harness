//! How a named file is drawn, and which written one it means.

use text_md::{BARE, CODE, IMAGE, TEXT};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Image,
    Code,
    Text,
    File,
}

/// What the panel draws for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    Svg,
    Page,
    Image,
    Markdown,
    Source,
}

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|w| w == word)
}

fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// A file and the line a link asks for, 0 with none.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRef {
    pub path: String,
    pub line: i64,
}

pub fn glyph_of(path: &str) -> Glyph {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = ext_of(name);
    if has(IMAGE, &ext) {
        Glyph::Image
    } else if has(TEXT, &ext) {
        Glyph::Text
    } else if has(CODE, &ext) || has(BARE, name) {
        Glyph::Code
    } else {
        Glyph::File
    }
}

pub fn preview_of(path: &str) -> Preview {
    match ext_of(path.rsplit('/').next().unwrap_or(path)).as_str() {
        "svg" => Preview::Svg,
        "html" | "htm" => Preview::Page,
        "md" | "markdown" | "mdx" => Preview::Markdown,
        ext if has(IMAGE, ext) => Preview::Image,
        _ => Preview::Source,
    }
}

/// The file a link names among those the session wrote: the path itself when
/// written, otherwise the one written path that ends in it.
pub fn written_match<'a>(path: &'a str, written: &'a [String]) -> &'a str {
    if written.iter().any(|w| w == path) {
        return path;
    }
    let suffix = format!("/{path}");
    let mut ends = written.iter().filter(|w| w.ends_with(&suffix));
    match (ends.next(), ends.next()) {
        (Some(one), None) => one,
        _ => path,
    }
}

/// A path relative to the project's root.
pub fn in_project(raw: &str, root: &str) -> String {
    let mut p = client::js::trim(raw);
    if !root.is_empty() {
        let base = root.strip_suffix('/').unwrap_or(root);
        if let Some(rest) = p.strip_prefix(base).and_then(|r| r.strip_prefix('/')) {
            p = rest;
        }
    }
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    p.to_owned()
}
