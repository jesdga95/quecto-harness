//! What the panel can show besides its fixed tabs: files the session wrote or
//! the reader opened, read from the transcript.

use crate::files::{Preview, in_project, preview_of};
use client::tools;
use client::{ProjectFile, TranscriptItem};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Svg,
    Page,
    File,
    Image,
    Markdown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Artifact {
    pub id: String,
    pub kind: ArtifactKind,
    pub name: String,
    pub source: String,
    pub complete: bool,
    pub title: String,
    pub path: String,
    /// The source is a write call's own text and may not be on disk yet.
    pub from_write: bool,
}

pub fn file_artifact_id(path: &str) -> String {
    format!("file:{path}")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Write {
    pub content: String,
    pub writing: bool,
}

/// The project paths the session wrote or edited. A call that changed a file
/// reports the lines it added; one that failed reports nothing.
pub fn written_paths(items: &[TranscriptItem], root: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in items.iter().filter_map(TranscriptItem::as_tool) {
        let added = t.meta.as_ref().and_then(|m| m.get("added"));
        if (t.name != tools::WRITE && t.name != tools::EDIT) || !added.is_some_and(Value::is_number)
        {
            continue;
        }
        if let Some(Value::String(path)) = t.args.get("path") {
            let path = in_project(path, root);
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

/// The drawable files the session wrote, in the order first written, each with
/// its last write.
pub fn written_previews(items: &[TranscriptItem], root: &str) -> Vec<(String, Write)> {
    let mut out: Vec<(String, Write)> = Vec::new();
    for t in items.iter().filter_map(TranscriptItem::as_tool) {
        if t.name != tools::WRITE {
            continue;
        }
        let (Some(Value::String(path)), Some(Value::String(content))) =
            (t.args.get("path"), t.args.get("content"))
        else {
            continue;
        };
        // A write that failed carries the error as its output.
        if !t.running && !(t.output.starts_with("wrote ") || t.output.starts_with("replaced ")) {
            continue;
        }
        let path = in_project(path, root);
        if preview_of(&path) == Preview::Source {
            continue;
        }
        let write = Write {
            content: content.clone(),
            writing: t.writing == Some(true),
        };
        match out.iter_mut().find(|(p, _)| *p == path) {
            Some(slot) => slot.1 = write,
            None => out.push((path, write)),
        }
    }
    out
}

/// A write still arriving is drawn from its arguments; otherwise the file as
/// last read wins.
pub fn project_artifacts(
    paths: &[String],
    files: &BTreeMap<String, ProjectFile>,
    writes: &[(String, Write)],
) -> Vec<Artifact> {
    paths
        .iter()
        .map(|path| {
            let write = writes.iter().find(|(p, _)| p == path).map(|(_, w)| w);
            let file = files.get(path);
            let from_write = write.is_some_and(|w| w.writing || file.is_none());
            let source = match write {
                Some(w) if from_write => w.content.clone(),
                _ => file.map(|f| f.content.clone()).unwrap_or_default(),
            };
            Artifact {
                id: file_artifact_id(path),
                kind: match preview_of(path) {
                    Preview::Svg => ArtifactKind::Svg,
                    Preview::Page => ArtifactKind::Page,
                    Preview::Image => ArtifactKind::Image,
                    Preview::Markdown => ArtifactKind::Markdown,
                    Preview::Source => ArtifactKind::File,
                },
                name: path.clone(),
                source,
                complete: !write.is_some_and(|w| w.writing),
                title: path.rsplit('/').next().unwrap_or(path).to_owned(),
                path: path.clone(),
                from_write,
            }
        })
        .collect()
}
