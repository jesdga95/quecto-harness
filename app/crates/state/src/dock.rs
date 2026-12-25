//! The panel beside the transcript: its section, tabs and the files it read.

use crate::artifacts::{Artifact, file_artifact_id, project_artifacts, written_previews};
use crate::files::FileRef;
use client::{ProjectDir, ProjectFile, TranscriptItem};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Section {
    Plan,
    #[default]
    Files,
    Git,
    Agents,
    Processes,
    Context,
    Attachments,
}

#[derive(Default)]
pub struct DockData {
    pub panel: bool,
    pub section: Section,
    pub artifact_id: String,
    /// The reader chose the artifact, so the panel stops following new ones.
    pub pinned: bool,
    /// Closed during this turn, so a new artifact does not open it again.
    pub dismissed: bool,
    pub wide: bool,
    /// The window is too narrow for the panel to sit beside the conversation.
    pub crowded: bool,
    /// The attachment shown, empty for the list.
    pub attachment: String,
    pub files: BTreeMap<String, ProjectFile>,
    pub file_errors: BTreeMap<String, String>,
    pub open_files: Vec<String>,
    /// The file and line a link asked for.
    pub mark: Option<FileRef>,
    pub tabs: Vec<String>,
    pub browse_dir: Option<ProjectDir>,
    pub browse_error: String,
    /// Artifacts already seen. Only a later one opens the panel.
    announced: BTreeSet<String>,
}

impl DockData {
    pub fn artifacts(&self, items: &[TranscriptItem], root: &str) -> Vec<Artifact> {
        let written = written_previews(items, root);
        let mut paths: Vec<String> = written.iter().map(|(p, _)| p.clone()).collect();
        for p in &self.open_files {
            if !paths.contains(p) {
                paths.push(p.clone());
            }
        }
        project_artifacts(&paths, &self.files, &written)
    }

    /// Forgets what belonged to the session.
    pub fn reset(&mut self) {
        let (panel, crowded) = (self.panel, self.crowded);
        *self = DockData {
            panel,
            crowded,
            ..Default::default()
        };
    }

    pub fn mark_announced(&mut self, artifacts: &[Artifact]) {
        self.announced = artifacts.iter().map(|a| a.id.clone()).collect();
    }

    /// Opens the panel on an artifact the stream has just started.
    pub fn announce(&mut self, artifacts: &[Artifact]) {
        for a in artifacts {
            if !self.announced.insert(a.id.clone()) {
                continue;
            }
            if !self.pinned {
                self.add_tab(&a.id);
                self.section = Section::Files;
                self.artifact_id.clone_from(&a.id);
            }
            if !self.dismissed {
                self.panel = true;
            }
        }
    }

    fn add_tab(&mut self, id: &str) {
        if !self.tabs.iter().any(|t| t == id) {
            self.tabs.push(id.to_owned());
        }
    }

    pub fn show_section(&mut self, section: Section) {
        self.section = section;
        self.dismissed = false;
        self.panel = true;
    }

    /// Closing during a turn keeps it closed until the next one.
    pub fn close(&mut self, busy: bool) {
        if self.panel && busy {
            self.dismissed = true;
        }
        self.panel = false;
        self.wide = false;
    }

    /// Choosing the newest goes back to following what comes next.
    pub fn show_artifact(&mut self, id: &str, newest: Option<&str>) {
        self.add_tab(id);
        self.show_section(Section::Files);
        id.clone_into(&mut self.artifact_id);
        self.pinned = newest != Some(id);
    }

    pub fn close_tab(&mut self, id: &str) {
        let Some(at) = self.tabs.iter().position(|t| t == id) else {
            return;
        };
        self.tabs.remove(at);
        if self
            .mark
            .as_ref()
            .is_some_and(|m| file_artifact_id(&m.path) == id)
        {
            self.mark = None;
        }
        if self.artifact_id != id {
            return;
        }
        let next = self
            .tabs
            .get(at)
            .or_else(|| at.checked_sub(1).and_then(|i| self.tabs.get(i)));
        self.pinned = next.is_some();
        self.artifact_id = next.cloned().unwrap_or_default();
    }
}
