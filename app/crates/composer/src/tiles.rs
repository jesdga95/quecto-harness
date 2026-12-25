//! Attachments waiting in the composer, each in its tile with a button that
//! removes it. Files are read and decoded once, off the main thread.

use gpui::prelude::*;
use gpui::{AnyElement, Context, div};
use media::tile::{Preview, decode, face, video_frame};
use state::attachments::{PreviewKind, preview_kind};
use theme::{ActiveTheme as _, u};
use ui::Icon;

use crate::Composer;

#[derive(Clone)]
pub(crate) struct Attachment {
    pub path: String,
    pub preview: Preview,
}

/// The largest file read from disk for its tile.
const READ_LIMIT: u64 = 16 * 1024 * 1024;

/// A file the server does not serve is read where it lies.
pub(crate) fn read_local(path: &str) -> Preview {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= READ_LIMIT);
    match std::fs::read(path) {
        Ok(bytes) if small => decode(path, bytes),
        _ => Preview::Plain,
    }
}

impl Composer {
    /// Fills in the tiles of a draft read back from disk.
    pub(crate) fn load_previews(&mut self, cx: &mut Context<Self>) {
        let plain = self
            .files
            .iter()
            .filter(|f| matches!(f.preview, Preview::Plain));
        for path in plain.map(|f| f.path.clone()).collect::<Vec<_>>() {
            self.load_preview(path, false, cx);
        }
    }

    /// Fills in the tile of a file just attached. `picked` files are read
    /// through the server, others from disk.
    pub(crate) fn load_preview(&mut self, path: String, picked: bool, cx: &mut Context<Self>) {
        let kind = preview_kind(&path, None);
        if kind == PreviewKind::Other {
            return;
        }
        let served = (picked && kind != PreviewKind::Video)
            .then(|| self.store.picked_bytes(path.clone(), cx));
        cx.spawn(async move |this, cx| {
            let bytes = match served {
                Some(reply) => reply.await.ok().and_then(Result::ok),
                None => None,
            };
            let at = path.clone();
            let preview = cx
                .background_spawn(async move {
                    match bytes {
                        Some(bytes) => decode(&at, bytes),
                        None if kind == PreviewKind::Video => video_frame(&at),
                        None => read_local(&at),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(file) = this.files.iter_mut().find(|f| f.path == path) {
                    file.preview = preview;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn tiles(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .gap(u(8.0))
            .mb(u(7.0))
            .px(u(8.75))
            .pt(u(5.25))
            .children(
                (0..self.files.len())
                    .map(|i| self.tile(i, &self.files[i], cx))
                    .collect::<Vec<_>>(),
            )
    }

    fn tile(&self, i: usize, file: &Attachment, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let muted = t.muted;
        let (scrim, scrim_hover, on_dark) = (t.scrim_4, t.scrim_5, t.on_dark);
        let path = file.path.clone();
        let body = face(&file.preview, &file.path, None, false, cx);
        let remove = path.clone();
        media::tile::frame(cx)
            .debug_selector(move || format!("composer.attachment:{path}"))
            .id(("tile", i))
            .text_color(muted)
            .tooltip(ui::Tooltip::text(file.path.clone()))
            .child(body)
            .child({
                let name = format!("composer.attachment_remove:{remove}");
                div()
                    .debug_selector(move || name.clone())
                    .id("remove")
                    .absolute()
                    .top(u(5.0))
                    .right(u(5.0))
                    .size(u(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(scrim)
                    .hover(move |s| s.bg(scrim_hover))
                    .cursor_pointer()
                    .child(Icon::X.size(13.0).color(on_dark))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.files.retain(|f| f.path != remove);
                        cx.notify();
                    }))
            })
            .into_any_element()
    }
}
