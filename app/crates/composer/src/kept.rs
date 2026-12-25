//! Drafts on disk, so that quitting the app loses none.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::Context;
use media::tile::Preview;
use serde::{Deserialize, Serialize};
use state::quote::Quote;

use crate::tiles::Attachment;
use crate::{Composer, Draft};

/// How long after a change the drafts are written.
const AFTER: Duration = Duration::from_secs(1);

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KeptDraft {
    text: String,
    files: Vec<String>,
    quotes: Vec<KeptQuote>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KeptQuote {
    text: String,
    note: String,
}

type Drafts = BTreeMap<String, KeptDraft>;

/// The file, what it holds, and the write that is due.
#[derive(Default)]
pub(crate) struct Kept {
    path: Option<PathBuf>,
    written: Drafts,
    due: Option<gpui::Task<()>>,
}

fn kept_quotes(quotes: &[Quote]) -> Vec<KeptQuote> {
    let kept = quotes.iter().map(|q| KeptQuote {
        text: q.text.clone(),
        note: q.note.clone(),
    });
    kept.collect()
}

fn kept_draft(text: String, files: &[Attachment], quotes: &[Quote]) -> KeptDraft {
    KeptDraft {
        text,
        files: files.iter().map(|f| f.path.clone()).collect(),
        quotes: kept_quotes(quotes),
    }
}

/// Holds a person's words, so nobody else may read it.
fn write(path: &Path, drafts: &Drafts) -> std::io::Result<()> {
    let next = path.with_extension("json.new");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?;
    file.write_all(&serde_json::to_vec_pretty(drafts)?)?;
    std::fs::rename(next, path)
}

impl Kept {
    /// Reads the drafts of the last run. An unreadable file reads as none, and
    /// a file that has gone since is left off its draft.
    pub(crate) fn open(path: Option<PathBuf>) -> (Kept, HashMap<String, Draft>) {
        let raw = path.as_deref().and_then(|p| std::fs::read(p).ok());
        let written: Drafts = raw
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let drafts = written.iter().map(|(key, d)| {
            let files = d.files.iter().filter(|f| Path::new(f).exists());
            let draft = Draft {
                text: d.text.clone(),
                files: files
                    .map(|f| Attachment {
                        path: f.clone(),
                        preview: Preview::Plain,
                    })
                    .collect(),
                quotes: d
                    .quotes
                    .iter()
                    .map(|q| Quote {
                        text: q.text.clone(),
                        note: q.note.clone(),
                    })
                    .collect(),
            };
            (key.clone(), draft)
        });
        let drafts = drafts.collect();
        let kept = Kept {
            path,
            written,
            due: None,
        };
        (kept, drafts)
    }

    /// Stops writing, for a composer whose drafts another one has taken.
    pub(crate) fn stop(&mut self) {
        *self = Kept::default();
    }
}

impl Composer {
    /// Writes the drafts a moment from now, once for a run of changes.
    pub(crate) fn keep_soon(&mut self, cx: &mut Context<Self>) {
        if self.kept.path.is_none() || self.kept.due.is_some() {
            return;
        }
        self.kept.due = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AFTER).await;
            this.update(cx, |this, cx| {
                this.kept.due = None;
                this.keep(cx);
            })
            .ok();
        }));
    }

    /// Writes every draft, the one on screen included, if any has changed.
    pub(crate) fn keep(&mut self, cx: &gpui::App) {
        let Some(path) = &self.kept.path else {
            return;
        };
        let mut drafts: Drafts = self
            .drafts
            .iter()
            .map(|(key, d)| {
                let kept = kept_draft(d.text.clone(), &d.files, &d.quotes);
                (key.clone(), kept)
            })
            .collect();
        let text = if self.shown.editing.is_empty() {
            self.text(cx).to_string()
        } else {
            self.held.clone()
        };
        let quotes = &self.store.quotes.read(cx).items;
        drafts.insert(
            self.shown.draft_key(),
            kept_draft(text, &self.files, quotes),
        );
        drafts.retain(|_, d| *d != KeptDraft::default());
        if drafts == self.kept.written {
            return;
        }
        match write(path, &drafts) {
            Ok(()) => self.kept.written = drafts,
            Err(e) => eprintln!("Save the drafts to {}: {e}", path.display()),
        }
    }
}
