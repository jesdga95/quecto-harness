//! What dialogs and pickers ask of the harness. Each answers a receiver that a
//! dialog can wait on, holding the error text on a failure; dropping it cancels
//! nothing.

use crate::notices::ToastKind;
use crate::store::Store;
use client::protocol as p;
use client::{
    Agent, ApiError, FileAction, McpProbe, McpServer, McpServerRecord, Memory, Probe, ProbeResult,
    RoutineDraft,
};
use futures::channel::oneshot;
use gpui::{App, AppContext as _, AsyncApp};

pub type Reply<T> = oneshot::Receiver<Result<T, String>>;

/// Base64 as the paste route takes it.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut three = [0u8; 3];
        three[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(DIGITS[(bits >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl Store {
    pub(crate) fn reply<T: 'static, F>(
        &self,
        cx: &mut App,
        work: impl FnOnce(Store, AsyncApp) -> F + 'static,
    ) -> Reply<T>
    where
        F: Future<Output = Result<T, String>> + 'static,
    {
        let (answer, waiting) = oneshot::channel();
        self.spawn(cx, |store, cx| async move {
            let _ = answer.send(work(store, cx).await);
        });
        waiting
    }

    /// Shows a failure the way every other one is shown, and hands its text on.
    pub(crate) fn report<T>(
        &self,
        got: Result<T, ApiError>,
        cx: &mut AsyncApp,
    ) -> Result<T, String> {
        let text = got.as_ref().err().map(|e| e.message.clone());
        cx.update(|cx| self.guard(got, cx))
            .ok_or_else(|| text.unwrap_or_default())
    }

    pub fn save_config(&self, patch: p::ConfigPatch, cx: &mut App) -> Reply<()> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.update_config(&patch).await;
            let config = store.report(got, &mut cx)?;
            cx.update(|cx| {
                Self::edit(&store.app, cx, |a| a.config = Some(config));
                store.sync_work_mode(cx);
            });
            Ok(())
        })
    }

    /// Pausing shows at once, and goes back if the harness refuses.
    pub fn save_search(&self, patch: p::SearchPatch, cx: &mut App) -> Reply<()> {
        let before = self.app.read(cx).search.clone();
        if let Some(paused) = patch.paused {
            Self::edit(&self.app, cx, |a| {
                if let Some(s) = &mut a.search {
                    s.paused = paused;
                }
            });
        }
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.update_search(&patch).await;
            let got = store.report(got, &mut cx);
            let search = got.as_ref().ok().cloned().or(before);
            cx.update(|cx| Self::edit(&store.app, cx, |a| a.search = search));
            got.map(drop)
        })
    }

    /// The local copy moves first, and goes back if the harness refuses.
    pub fn save_agent(
        &self,
        id: String,
        now: Agent,
        patch: p::AgentPatch,
        cx: &mut App,
    ) -> Reply<Agent> {
        let before = self
            .app
            .read(cx)
            .agents
            .iter()
            .find(|a| a.id == id)
            .cloned();
        let put = |store: &Store, id: &str, agent: Agent, cx: &mut App| {
            Self::edit(&store.app, cx, |a| {
                if let Some(slot) = a.agents.iter_mut().find(|a| a.id == id) {
                    *slot = agent;
                }
            });
        };
        put(self, &id, now, cx);
        self.reply(cx, move |store, mut cx| async move {
            let got = store.client.update_agent(&id, &patch).await;
            let got = store.report(got, &mut cx);
            if let Some(agent) = got.as_ref().ok().cloned().or(before) {
                cx.update(|cx| put(&store, &id, agent, cx));
            }
            got
        })
    }

    pub fn add_agent(&self, patch: p::AgentPatch, cx: &mut App) -> Reply<Agent> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.create_agent(&patch).await;
            let made = store.report(got, &mut cx)?;
            store.refresh_state(&mut cx).await;
            Ok(made)
        })
    }

    pub fn remove_agent(&self, id: String, cx: &mut App) -> Reply<()> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.delete_agent(&id).await;
            store.report(got, &mut cx)?;
            store.refresh_state(&mut cx).await;
            Ok(())
        })
    }

    /// The list is written whole.
    pub fn save_mcp(&self, servers: Vec<McpServerRecord>, cx: &mut App) -> Reply<Vec<McpServer>> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.save_mcp(servers).await;
            let list = store.report(got, &mut cx)?;
            cx.update(|cx| Self::edit(&store.app, cx, |a| a.mcp.clone_from(&list)));
            Ok(list)
        })
    }

    /// An empty id makes a new routine. Answers its id.
    pub fn save_routine(&self, id: String, draft: RoutineDraft, cx: &mut App) -> Reply<String> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.save_routine(&id, &draft).await;
            let id = store.report(got, &mut cx)?;
            store.load_routines(&mut cx).await;
            Ok(id)
        })
    }

    pub fn delete_routine(&self, id: String, cx: &mut App) -> Reply<()> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.delete_routine(&id).await;
            let got = store.report(got, &mut cx);
            store.load_routines(&mut cx).await;
            got
        })
    }

    pub fn run_routine(&self, id: String, cx: &mut App) -> Reply<()> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.run_routine(&id).await;
            let got = store.report(got, &mut cx);
            store.load_routines(&mut cx).await;
            got.map(drop)
        })
    }

    pub fn rename_session(&self, id: String, title: String, cx: &mut App) -> Reply<()> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.rename_session(&id, &title).await;
            store.report(got, &mut cx)?;
            store.load_sessions(&mut cx).await;
            Ok(())
        })
    }

    pub fn load_memory(&self, cx: &mut App) -> Reply<Memory> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.get_memory().await;
            store.report(got, &mut cx)
        })
    }

    /// `base` is the list that was edited. `replace` writes over an unreadable
    /// file.
    pub fn save_memory(
        &self,
        base: Vec<String>,
        notes: Vec<String>,
        replace: bool,
        cx: &mut App,
    ) -> Reply<Vec<String>> {
        self.reply(cx, move |store, mut cx| async move {
            let got = store.client.save_memory(base, notes, replace).await;
            store.report(got, &mut cx)
        })
    }

    pub fn probe_agent(
        &self,
        at: p::AgentProbeRequest,
        refresh: bool,
        cx: &mut App,
    ) -> Reply<Probe> {
        self.reply(cx, move |store, mut cx| async move {
            let got = store.client.probe_agent(&at, refresh).await;
            store.report(got, &mut cx)
        })
    }

    pub fn probe_search(&self, at: p::SearchProbeRequest, cx: &mut App) -> Reply<ProbeResult> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.probe_search(&at).await;
            store.report(got, &mut cx)
        })
    }

    pub fn probe_mcp(&self, server: McpServerRecord, cx: &mut App) -> Reply<McpProbe> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.probe_mcp(&server).await;
            store.report(got, &mut cx)
        })
    }

    /// The host's file dialog. Empty when it is dismissed.
    pub fn pick_attachments(&self, cx: &mut App) -> Reply<Vec<String>> {
        self.reply(cx, |store, mut cx| async move {
            let got = store.client.pick_files().await;
            store.report(got, &mut cx)
        })
    }

    /// Files of the open project for an @ mention. A failure shows nowhere.
    pub fn find_files(&self, query: String, cx: &mut App) -> Reply<Vec<String>> {
        let project = self.app.read(cx).project_path.clone();
        self.reply(cx, |store, _| async move {
            if project.is_empty() {
                return Ok(Vec::new());
            }
            let got = store.client.find_files(&project, &query).await;
            got.map_err(|e| e.message)
        })
    }

    /// Stores pasted bytes with the harness. Answers the path to attach.
    pub fn paste_file(&self, name: String, bytes: Vec<u8>, cx: &mut App) -> Reply<String> {
        self.reply(cx, |store, mut cx| async move {
            let data = cx.background_spawn(async move { base64(&bytes) }).await;
            let got = store.client.paste_file(&name, data).await;
            store.report(got, &mut cx)
        })
    }

    /// The bytes of a picked file, for its tile. A failure shows nowhere.
    pub fn picked_bytes(&self, path: String, cx: &mut App) -> Reply<Vec<u8>> {
        self.reply(cx, |store, _| async move {
            let got = store.client.picked_bytes(&path).await;
            got.map(|r| r.body).map_err(|e| e.message)
        })
    }

    /// Reveals, copies or opens a file of the project, with a conversation
    /// open or not.
    pub fn file_action(&self, path: String, action: FileAction, cx: &mut App) -> Reply<()> {
        let project = self.app.read(cx).project_path.clone();
        self.reply(cx, move |store, cx| async move {
            if project.is_empty() {
                return Err("No project is open".to_owned());
            }
            let got = store.client.file_action(&project, &path, action).await;
            got.map_err(|e| {
                cx.update(|cx| store.toast(&e.message, ToastKind::Error, false, cx));
                e.message
            })
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_pads_the_last_group() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
            (&[0xff, 0xfe], "//4="),
        ] {
            assert_eq!(super::base64(bytes), text);
        }
    }
}
