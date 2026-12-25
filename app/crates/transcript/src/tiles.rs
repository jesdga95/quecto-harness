//! The files of a sent message, each in a tile that shows what is in it.
//! Previews are read and scaled off the drawing thread, and the ones not
//! drawn for longest are let go.

use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, RenderImage, SharedString, div};
use media::TempMedia;
use media::tile::{self, Preview};
use state::attachments::{PreviewKind, preview_kind};
use state::client::Attached;
use state::format::bytes;
use theme::{ActiveTheme as _, u};
use ui::Tooltip;

use crate::view::TranscriptView;

/// Pixels a preview is scaled to: a tile at twice its size.
const SIDE: u32 = 224;
/// Previews held at once, which is more than any screen shows.
const HELD: usize = 64;

struct Held {
    /// `None` while it loads.
    preview: Option<Preview>,
    used: u64,
}

#[derive(Default)]
pub(crate) struct Previews {
    held: HashMap<String, Held>,
    clock: u64,
}

/// The textures a preview owns and nothing else holds.
fn texture(preview: &Preview) -> Option<std::sync::Arc<RenderImage>> {
    match preview {
        Preview::Picture(image) | Preview::Video(image) | Preview::Pdf(image) => {
            Some(image.clone())
        }
        _ => None,
    }
}

impl Previews {
    pub(crate) fn keys(&self) -> Vec<String> {
        self.held.keys().cloned().collect()
    }

    fn drop_beyond(&mut self, keep: usize, cx: &mut App) {
        while self.held.len() > keep {
            let Some(oldest) = self
                .held
                .iter()
                .min_by_key(|(_, h)| h.used)
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            let gone = self.held.remove(&oldest).and_then(|h| h.preview);
            if let Some(image) = gone.as_ref().and_then(texture) {
                // Deferred, since the window drawing now cannot be reached yet.
                cx.defer(move |cx| cx.drop_image(image, None));
            }
        }
    }

    pub(crate) fn clear(&mut self, cx: &mut App) {
        self.drop_beyond(0, cx);
    }
}

/// Whether a file's tile shows what is in it, which needs the server's copy of
/// a picture, or the text sent with the message.
fn previewed(file: &Attached) -> bool {
    match preview_kind(&file.path, Some(&file.kind)) {
        PreviewKind::Image | PreviewKind::Video | PreviewKind::Pdf => file.file.is_some(),
        PreviewKind::Text | PreviewKind::Markdown => file.content.is_some(),
        PreviewKind::Other => false,
    }
}

impl TranscriptView {
    /// What a file's tile shows now, starting to load it the first time.
    fn preview(&mut self, file: &Attached, cx: &mut Context<Self>) -> Option<Preview> {
        if !previewed(file) {
            return Some(Preview::Plain);
        }
        let key = match &file.file {
            Some(stored) => stored.clone(),
            None => format!("{}\0{:?}", file.path, file.content),
        };
        self.previews.clock += 1;
        let used = self.previews.clock;
        if let Some(held) = self.previews.held.get_mut(&key) {
            held.used = used;
            return held.preview.clone();
        }
        self.previews.drop_beyond(HELD - 1, cx);
        let kind = preview_kind(&file.path, Some(&file.kind));
        let path = file.path.clone();
        // A text file's first lines are already here.
        let preview = matches!(kind, PreviewKind::Text | PreviewKind::Markdown).then(|| {
            let content = file.content.clone().unwrap_or_default();
            tile::decode(&path, content.into_bytes())
        });
        let held = Held {
            preview: preview.clone(),
            used,
        };
        self.previews.held.insert(key.clone(), held);
        if preview.is_some() {
            return preview;
        }
        let Some(stored) = file.file.clone() else {
            return Some(Preview::Plain);
        };
        let client = self.store.client.clone();
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let body = match client.attachment_bytes(&stored).await {
                Ok(response) if response.status == 200 => Some(response.body),
                _ => None,
            };
            let preview = cx
                .background_spawn(async move {
                    let Some(body) = body else {
                        return Preview::Plain;
                    };
                    match kind {
                        PreviewKind::Image => tile::picture(&path, body, SIDE, svg),
                        PreviewKind::Video => {
                            let extension = path.rsplit('.').next().unwrap_or("mp4");
                            TempMedia::new(&body, extension).map_or(Preview::Plain, |temp| {
                                tile::video_frame(&temp.path().to_string_lossy())
                            })
                        }
                        _ => tile::decode(&path, body),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(held) = this.previews.held.get_mut(&key) {
                    held.preview = Some(preview);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        None
    }

    /// The tiles of a message. `owner` is the stored message's id, which gives
    /// each tile a key the panel can open it by.
    pub(crate) fn tiles(
        &mut self,
        owner: Option<&str>,
        files: &[Attached],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tiles: Vec<AnyElement> = files
            .iter()
            .enumerate()
            .map(|(n, file)| self.tile(owner, n, file, cx))
            .collect();
        div()
            .flex()
            .flex_wrap()
            .gap(u(8.0))
            .children(tiles)
            .into_any_element()
    }

    fn tile(
        &mut self,
        owner: Option<&str>,
        n: usize,
        file: &Attached,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let preview = self.preview(file, cx);
        let kind = preview_kind(&file.path, Some(&file.kind));
        let refused = file.refused.as_deref().filter(|r| !r.is_empty());
        let note: Option<SharedString> = match refused {
            Some(_) => Some("Not sent".into()),
            None => (file.bytes > 0).then(|| bytes(file.bytes).into()),
        };
        // A picture or a video still loading is an empty box, as an image
        // not yet fetched is.
        let waiting = preview.is_none() && matches!(kind, PreviewKind::Image | PreviewKind::Video);
        let face = (!waiting).then(|| {
            let shown = preview.unwrap_or(Preview::Plain);
            tile::face(&shown, &file.path, note, refused.is_some(), cx)
        });
        let title = refused.map_or_else(|| file.path.clone(), |r| format!("Not sent: {r}"));
        let t = cx.theme();
        let strong = t.border_2;
        let selector = format!("transcript.tile:{}", file.path);
        let store = self.store.clone();
        let key = owner.map(|id| format!("{id}:{n}"));
        tile::frame(cx)
            .id(SharedString::from(format!(
                "tile:{}:{n}",
                owner.unwrap_or("edit")
            )))
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(title))
            .when_some(key, |d, key| {
                d.cursor_pointer()
                    .hover(|s| s.border_color(strong))
                    .on_click(move |_, _, cx| store.open_attachment(key.clone(), cx))
            })
            .children(face)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_previews_drawn_longest_ago_go_first(cx: &mut gpui::TestAppContext) {
        let mut previews = Previews::default();
        for used in 0..5 {
            let held = Held {
                preview: Some(Preview::Plain),
                used,
            };
            previews.held.insert(used.to_string(), held);
        }
        cx.update(|cx| previews.drop_beyond(2, cx));
        let mut left: Vec<&str> = previews.held.keys().map(String::as_str).collect();
        left.sort();
        assert_eq!(left, ["3", "4"]);
    }
}
