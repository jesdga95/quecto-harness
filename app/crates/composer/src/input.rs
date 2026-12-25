//! The field: its keys, paste, dropped and picked files, file mentions and the
//! recall of sent messages.

use std::path::PathBuf;
use std::time::Duration;

use cards::CardKey;
use gpui::prelude::*;
use gpui::{
    ClipboardEntry, Context, ImageFormat, Keystroke, SharedString, Window, deferred, div, px,
    relative,
};
use state::client::TranscriptItem;
use state::client::protocol::WorkMode;
use state::files::{Glyph, glyph_of};
use state::quote::split_quotes;
use theme::{ActiveTheme as _, u};
use ui::input::engine::{Enter, Escape, MoveDown, MoveUp, Paste, Textarea};
use ui::input::{Pasted, pasted};
use ui::{FocusNext, FocusPrevious};
use ui::{Icon, MenuRow, overlay};

use crate::mention::{at_caret, insertion};
use crate::tiles::Attachment;
use crate::{Composer, MAX_FILES};
use media::tile::{Preview, decode};

/// Pasted text longer than this is attached as a file, since it would be too
/// long to read or edit in the field.
const MAX_PASTED_TEXT: usize = 2048;
/// How long typing rests before files are searched.
const SEARCH_DELAY: Duration = Duration::from_millis(90);
/// How far back from the caret an `@` is looked for, in bytes.
const MENTION_REACH: usize = 512;

pub(crate) struct Mention {
    at: usize,
    query: String,
    hits: Vec<String>,
    pick: usize,
}

/// The name a pasted image is stored under, by what the clipboard says it is.
fn image_name(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("Pasted image.png"),
        ImageFormat::Jpeg => Some("Pasted image.jpg"),
        ImageFormat::Gif => Some("Pasted image.gif"),
        ImageFormat::Webp => Some("Pasted image.webp"),
        _ => None,
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl Composer {
    /// The field changed under the user's hands.
    pub(crate) fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recalled = None;
        if !self.shown.editing.is_empty() {
            let text = self.text(cx).to_string();
            self.store.set_edit_text(text, cx);
        }
        self.read_mention(window, cx);
        cx.notify();
    }

    fn read_mention(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let found = {
            let field = self.field.read(cx);
            let (text, cursor) = (field.text(), field.cursor());
            let mut start = cursor.saturating_sub(MENTION_REACH);
            while !text.is_char_boundary(start) {
                start += 1;
            }
            let before = text.slice(start..cursor).to_string();
            at_caret(&before, start == 0).map(|(at, q)| (start + at, q.to_owned()))
        };
        let Some((at, query)) = found else {
            if self.mention.take().is_some() {
                self.search = None;
                cx.notify();
            }
            return;
        };
        if self.mention.as_ref().is_some_and(|m| m.query == query) {
            return;
        }
        // The list under the old word stays until the new one answers.
        let (hits, pick) = self
            .mention
            .take()
            .map_or_else(Default::default, |m| (m.hits, m.pick));
        self.mention = Some(Mention {
            at,
            query: query.clone(),
            hits,
            pick,
        });
        self.search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let Ok(reply) = this.update(cx, |this, cx| this.store.find_files(query, cx)) else {
                return;
            };
            let found = reply.await.ok().and_then(Result::ok).unwrap_or_default();
            this.update(cx, |this, cx| {
                if let Some(m) = &mut this.mention {
                    m.hits = found;
                    m.pick = 0;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn choose(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.mention.take() else {
            return;
        };
        self.search = None;
        let (range, insert) = insertion(m.at, &m.query, path);
        self.field.update(cx, |f, cx| {
            f.set_selected_range(range, cx);
            f.replace(insert, window, cx);
            f.focus(window, cx);
        });
        self.typed(window, cx);
    }

    /// The path marked in the list, while it is showing.
    fn picked_hit(&self) -> Option<String> {
        let m = self.mention.as_ref()?;
        m.hits.get(m.pick).cloned()
    }

    fn step_hit(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.mention.as_mut().filter(|m| !m.hits.is_empty()) else {
            return false;
        };
        let n = m.hits.len();
        m.pick = (m.pick + if down { 1 } else { n - 1 }) % n;
        cx.notify();
        true
    }

    /// Up and Down at the edge of an empty or recalled message walk through the
    /// messages sent in this session.
    fn recall(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.shown.editing.is_empty() {
            return false;
        }
        let field = self.field.read(cx);
        let row = field.cursor_position().line as usize;
        let last = field.text().to_string().matches('\n').count();
        let empty = field.text().len() == 0;
        match &self.recalled {
            Some(_) if older && row != 0 => return false,
            Some(_) if !older && row != last => return false,
            None if !older || !empty => return false,
            _ => {}
        }
        let sent: Vec<String> = self
            .store
            .session
            .read(cx)
            .items
            .iter()
            .rev()
            .filter_map(|item| match item {
                TranscriptItem::User(u) if u.from.is_empty() => Some(split_quotes(&u.text).1),
                _ => None,
            })
            .filter(|text| !text.is_empty())
            .collect();
        let next = match (&self.recalled, older) {
            (None, _) => Some(0),
            (Some((at, _)), true) => Some(at + 1),
            (Some((at, _)), false) => at.checked_sub(1),
        };
        match next {
            Some(at) if at < sent.len() => {
                let text = sent[at].clone();
                self.set_text(text.clone(), window, cx);
                self.recalled = Some((at, text));
            }
            // Past the newest is the empty field again.
            None => {
                self.set_text(String::new(), window, cx);
                self.recalled = None;
            }
            Some(_) => {}
        }
        cx.notify();
        true
    }

    fn answer_card(&mut self, key: CardKey, cx: &mut Context<Self>) -> bool {
        self.cards.update(cx, |d, cx| d.answer_key(key, cx))
    }

    fn enter(&mut self, e: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        // A key confirming a composed character is the input method's.
        if self.field.read(cx).is_composing() {
            return;
        }
        if !e.shift {
            if let Some(path) = self.picked_hit() {
                self.choose(&path, window, cx);
            } else if !(self.is_empty(cx) && self.answer_card(CardKey::Enter, cx)) {
                self.submit(window, cx);
            }
            cx.stop_propagation();
        }
    }

    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.field.read(cx).is_composing() {
            return;
        }
        if self.mention.take().is_some() {
            self.search = None;
            cx.notify();
        } else if !self.shown.editing.is_empty() {
            self.store.cancel_steer_edit(cx);
        } else if !(self.is_empty(cx) && self.answer_card(CardKey::Escape, cx)) {
            return;
        }
        let _ = window;
        cx.stop_propagation();
    }

    fn tab(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        match self.picked_hit() {
            Some(path) => self.choose(&path, window, cx),
            None => window.focus_next(cx),
        }
        cx.stop_propagation();
    }

    fn back_tab(&mut self, _: &FocusPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown.offers_plan {
            let next = match self.shown.mode {
                WorkMode::Plan => WorkMode::Execute,
                _ => WorkMode::Plan,
            };
            self.store.set_work_mode(next, cx);
        } else {
            window.focus_prev(cx);
        }
        cx.stop_propagation();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.shown.disabled() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        match pasted(&item) {
            Some(Pasted::Files(paths)) => self.attach_paths(paths, cx),
            Some(Pasted::Image(_)) => {
                let images: Vec<_> = item
                    .into_entries()
                    .filter_map(|entry| match entry {
                        ClipboardEntry::Image(image) => Some(image),
                        _ => None,
                    })
                    .filter_map(|image| Some((image_name(image.format)?, image.bytes)))
                    .collect();
                if images.is_empty() {
                    return;
                }
                for (name, bytes) in images {
                    self.add_pasted(name, bytes, cx);
                }
            }
            Some(Pasted::Text(text)) if utf16_len(&text) > MAX_PASTED_TEXT => {
                self.add_pasted("Pasted text.txt", text.into_bytes(), cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Stores pasted bytes with the server and attaches the path it gives back.
    fn add_pasted(&mut self, name: &'static str, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.files.len() >= MAX_FILES {
            return;
        }
        let key = self.shown.draft_key();
        let stored = self.store.paste_file(name.to_owned(), bytes.clone(), cx);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(path)) = stored.await else {
                return;
            };
            let preview = cx
                .background_spawn(async move { decode(name, bytes) })
                .await;
            this.update(cx, |this, cx| {
                // It belongs to the draft it was pasted into.
                let files = if this.shown.draft_key() == key {
                    &mut this.files
                } else {
                    &mut this.drafts.entry(key).or_default().files
                };
                if files.len() < MAX_FILES && !files.iter().any(|f| f.path == path) {
                    files.push(Attachment { path, preview });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Attaches files by path, up to the limit.
    fn attach(&mut self, paths: Vec<String>, picked: bool, cx: &mut Context<Self>) {
        for path in paths {
            if self.files.len() < MAX_FILES && !self.files.iter().any(|f| f.path == path) {
                self.files.push(Attachment {
                    path: path.clone(),
                    preview: Preview::Plain,
                });
                self.load_preview(path, picked, cx);
            }
        }
        cx.notify();
    }

    /// Files dropped on the composer or copied from the file manager.
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.shown.disabled() {
            return;
        }
        let files = paths
            .into_iter()
            .filter(|p| p.is_file())
            .filter_map(|p| p.into_os_string().into_string().ok())
            .collect();
        self.attach(files, false, cx);
    }

    /// The system's file dialog, through the server.
    pub(crate) fn pick_files(&mut self, cx: &mut Context<Self>) {
        if self.shown.disabled() || self.files.len() >= MAX_FILES {
            return;
        }
        let reply = self.store.pick_attachments(cx);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(paths)) = reply.await else {
                return;
            };
            this.update(cx, |this, cx| this.attach(paths, true, cx))
                .ok();
        })
        .detach();
    }

    fn visible(&self, cx: &gpui::App) -> bool {
        let dock = self.store.dock.read(cx);
        !(dock.panel && (dock.wide || dock.crowded))
    }

    /// Cmd+U picks files. Enter and Escape answer the oldest permission card
    /// while no field or control has the keys. Answers whether it took one.
    pub(crate) fn page_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = key.modifiers;
        if key.key == "u" && (m.platform || m.control) && !m.alt && !m.shift {
            if self.shown.disabled()
                || self.files.len() >= MAX_FILES
                || overlay::any_open(window, cx)
                || !self.visible(cx)
            {
                return false;
            }
            self.pick_files(cx);
            return true;
        }
        let answer = match key.key.as_str() {
            "enter" => CardKey::Enter,
            "escape" => CardKey::Escape,
            _ => return false,
        };
        if m.modified() || overlay::any_open(window, cx) || !self.visible(cx) {
            return false;
        }
        let busy = window.context_stack().iter().any(|c| c.contains("Input"))
            || window.focused(cx).is_some_and(|f| f.tab_stop);
        !busy && self.answer_card(answer, cx)
    }

    fn mention_list(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let m = self.mention.as_ref().filter(|m| !m.hits.is_empty())?;
        let muted = cx.theme().muted;
        let rows = m.hits.iter().enumerate().map(|(i, path)| {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            let icon = match glyph_of(path) {
                Glyph::Image => Icon::FileImage,
                Glyph::Code => Icon::FileCode,
                Glyph::Text => Icon::FileText,
                Glyph::File => Icon::File,
            };
            let chosen = path.clone();
            let mut row = MenuRow::new(("mention", i), SharedString::from(name.to_owned()))
                .selector(format!("composer.mention:{path}"))
                .icon(icon)
                .on(i == m.pick)
                .on_click(cx.listener(move |this, _, window, cx| this.choose(&chosen, window, cx)));
            if !dir.is_empty() {
                row = row.meta(
                    div()
                        .pl(u(10.5))
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(u(12.0))
                        .line_height(u(18.0))
                        .text_color(muted)
                        .child(SharedString::from(dir.to_owned())),
                );
            }
            div()
                .id(("mention-row", i))
                .flex_none()
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = &mut this.mention
                        && m.pick != i
                    {
                        m.pick = i;
                        cx.notify();
                    }
                }))
                .child(row)
        });
        let rows: Vec<_> = rows.collect();
        Some(
            deferred(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(relative(1.0))
                    .pb(u(10.5))
                    .child(
                        ui::surface(cx)
                            .id("mention-list")
                            .occlude()
                            .max_h(u(280.0))
                            .overflow_y_scroll()
                            // A press on a row leaves the caret in the field.
                            .capture_any_mouse_down(|_, window, _| window.prevent_default())
                            .children(rows),
                    ),
            )
            .into_any_element(),
        )
    }

    pub(crate) fn field_area(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let list = self.mention_list(cx);
        let ink = cx.theme().text;
        div()
            .relative()
            .px(u(8.75))
            .pt(u(5.25))
            .children(list)
            .child(
                div()
                    .debug_selector(|| "composer.input".into())
                    .w_full()
                    .min_h(u(34.0))
                    .py(u(6.0))
                    .text_size(u(14.0))
                    .line_height(u(22.0))
                    .text_color(ink)
                    .capture_action(cx.listener(Self::enter))
                    .capture_action(cx.listener(Self::escape))
                    .capture_action(cx.listener(Self::tab))
                    .capture_action(cx.listener(Self::back_tab))
                    .capture_action(cx.listener(Self::paste))
                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                        if this.step_hit(false, cx) || this.recall(true, window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                        if this.step_hit(true, cx) || this.recall(false, window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.read_mention(window, cx)),
                    )
                    .child(Textarea::new(&self.field)),
            )
    }
}
