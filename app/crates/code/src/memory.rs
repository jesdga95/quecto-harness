//! What outlives a row scrolling out of view: built documents, and which
//! blocks the reader opened.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Global, SharedString};

use crate::Doc;

#[derive(Default)]
pub struct Memory {
    docs: HashMap<SharedString, (u64, Arc<Doc>)>,
    toggled: HashMap<SharedString, bool>,
}

impl Global for Memory {}

impl Memory {
    /// What the reader last chose for the block of this key.
    pub fn toggled(key: &str, cx: &App) -> Option<bool> {
        cx.try_global::<Memory>()
            .and_then(|m| m.toggled.get(key).copied())
    }

    pub fn is_open(key: &str, cx: &App) -> bool {
        Memory::toggled(key, cx).unwrap_or(false)
    }

    pub fn set_open(key: SharedString, open: bool, cx: &mut App) {
        cx.default_global::<Memory>().toggled.insert(key, open);
    }
}

/// The document under `key`, built again only when `fingerprint` changes.
pub fn cached(
    key: impl Into<SharedString>,
    fingerprint: u64,
    cx: &mut App,
    build: impl FnOnce() -> Doc,
) -> Arc<Doc> {
    let key = key.into();
    let memory = cx.default_global::<Memory>();
    if let Some((held, doc)) = memory.docs.get(&key)
        && *held == fingerprint
    {
        return doc.clone();
    }
    let doc = Arc::new(build());
    memory.docs.insert(key, (fingerprint, doc.clone()));
    doc
}

/// Forgets everything, for a change of conversation.
pub fn clear(cx: &mut App) {
    *cx.default_global::<Memory>() = Memory::default();
    crate::select::clear(cx);
}
