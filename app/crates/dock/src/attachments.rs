//! The session's attachments: a row per file grouped by message, and one file
//! at a time with its preview.

use std::{collections::HashMap, path::Path, sync::Arc};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Entity, ImageSource, KeystrokeEvent, ObjectFit, Pixels,
    RenderImage, ScrollEvent, ScrollHandle, SharedString, Subscription, WeakEntity, Window, canvas,
    div, img,
};
use media::{Frame, PdfView, TempMedia, VideoView};
use state::{
    Store,
    attachments::{PreviewKind, preview_kind},
    client::Attached,
    derived::{AttachmentGroup, session_attachments},
    format::{bytes as size_label, file_kind, file_name},
    notices::ToastKind,
};
use text::{Prose, ProseState};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{ContextMenuExt as _, CopyButton, EmptyState, Icon, IconButton, MenuItem};

use crate::parts::{self, file_icon, note, path_row, section, text, wait};
use crate::picture;

/// The scales an image steps through, of its own pixels.
const STOPS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];

/// Room kept round a fitted image.
const INSET: f32 = 20.0;

/// What the shown file is drawn with.
enum Body {
    Loading,
    Failed(String),
    Image(Arc<RenderImage>),
    Video(Entity<VideoView>, #[allow(dead_code)] TempMedia),
    Pdf(Entity<PdfView>, Arc<Vec<u8>>),
    Text,
    Other,
}

struct Open {
    key: String,
    file: Attached,
    kind: PreviewKind,
    body: Body,
    _watch: Option<Subscription>,
}

pub struct AttachmentsPane {
    store: Store,
    groups: Vec<AttachmentGroup>,
    open: Option<Open>,
    thumbs: HashMap<String, Option<Arc<RenderImage>>>,
    /// Markdown shown as its source.
    code: bool,
    /// The scale of an image; fitted to the panel without one.
    zoom: Option<f32>,
    stage: Bounds<Pixels>,
    prose: Option<(String, Entity<ProseState>)>,
    /// A copy of the shown file that another application was given.
    handed: Option<TempMedia>,
    scroll: ScrollHandle,
    _watch: [Subscription; 3],
}

impl AttachmentsPane {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = this
                .update(cx, |this, cx| this.key(event, window, cx))
                .unwrap_or(false);
            if taken {
                cx.stop_propagation();
            }
        });
        let watch = [
            cx.observe(&store.dock, |this, _, cx| this.refresh(cx)),
            cx.observe(&store.session, |this, _, cx| this.refresh(cx)),
            keys,
        ];
        let mut this = Self {
            store,
            groups: Vec::new(),
            open: None,
            thumbs: HashMap::new(),
            code: false,
            zoom: None,
            stage: Bounds::default(),
            prose: None,
            handed: None,
            scroll: ScrollHandle::new(),
            _watch: watch,
        };
        this.refresh(cx);
        this
    }

    pub fn scroll_offset(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    fn files(&self) -> impl Iterator<Item = &(String, Attached)> {
        self.groups.iter().flat_map(|g| g.files.iter())
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.groups = session_attachments(&self.store.session.read(cx).items);
        let asked = self.store.dock.read(cx).attachment.clone();
        let found = self.files().find(|(k, _)| *k == asked).cloned();
        match found {
            Some((key, file)) => {
                if self.open.as_ref().is_none_or(|o| o.key != key) {
                    self.show(key, file, cx);
                }
            }
            None => self.open = None,
        }
        if self.open.is_none() {
            self.load_thumbs(cx);
        }
        cx.notify();
    }

    fn show(&mut self, key: String, file: Attached, cx: &mut Context<Self>) {
        (self.code, self.zoom, self.prose, self.handed) = (false, None, None, None);
        self.scroll = ScrollHandle::new();
        let kind = preview_kind(&file.path, Some(&file.kind));
        let stored = file.file.clone();
        let body = match kind {
            PreviewKind::Image | PreviewKind::Video | PreviewKind::Pdf if stored.is_some() => {
                Body::Loading
            }
            PreviewKind::Markdown | PreviewKind::Text
                if file.content.as_ref().is_some_and(|c| !c.is_empty()) =>
            {
                Body::Text
            }
            _ => Body::Other,
        };
        let loading = matches!(body, Body::Loading);
        self.open = Some(Open {
            key: key.clone(),
            file: file.clone(),
            kind,
            body,
            _watch: None,
        });
        let Some(stored) = stored.filter(|_| loading) else {
            return;
        };
        let got = picture::fetch(&self.store, picture::Source::Stored(stored), cx);
        cx.spawn(async move |this, cx| {
            let got = got.await;
            let image = match (&got, kind) {
                (Ok(body), PreviewKind::Image) => {
                    let (path, body) = (file.path.clone(), body.clone());
                    Some(cx.update(|cx| picture::decode(&path, body, cx)).await)
                }
                _ => None,
            };
            this.update(cx, |this, cx| {
                if this.open.as_ref().is_some_and(|o| o.key == key) {
                    this.loaded(got, image, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn loaded(
        &mut self,
        got: Result<Vec<u8>, String>,
        image: Option<Result<Arc<RenderImage>, String>>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.body = match (got, image) {
            (Err(_), _) | (_, Some(Err(_))) => {
                Body::Failed("This file could not be opened.".to_owned())
            }
            (Ok(_), Some(Ok(image))) => Body::Image(image),
            (Ok(body), None) if open.kind == PreviewKind::Video => {
                let extension = open.file.path.rsplit('.').next().unwrap_or("mp4");
                match TempMedia::new(&body, extension) {
                    Ok(temp) => {
                        let path = temp.path().to_owned();
                        let name = open.file.path.clone();
                        let view = cx.new(|_| VideoView::new(path, name));
                        open._watch = Some(cx.observe(&view, |_, _, cx| cx.notify()));
                        Body::Video(view, temp)
                    }
                    Err(e) => Body::Failed(format!("The video could not be opened: {e}")),
                }
            }
            (Ok(body), None) => {
                let body = Arc::new(body);
                let view = cx.new(|_| PdfView::new(body.clone()));
                Body::Pdf(view, body)
            }
        };
        cx.notify();
    }

    fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, Attached, PreviewKind)> = self
            .files()
            .filter(|(key, _)| !self.thumbs.contains_key(key))
            .map(|(key, f)| (key.clone(), f.clone(), preview_kind(&f.path, Some(&f.kind))))
            .filter(|(_, f, kind)| {
                f.file.is_some() && matches!(kind, PreviewKind::Image | PreviewKind::Video)
            })
            .collect();
        for (key, file, kind) in wanted {
            self.thumbs.insert(key.clone(), None);
            let Some(stored) = file.file.clone() else {
                continue;
            };
            let got = picture::fetch(&self.store, picture::Source::Stored(stored), cx);
            cx.spawn(async move |this, cx| {
                let Ok(body) = got.await else { return };
                let thumb = if kind == PreviewKind::Image {
                    cx.update(|cx| picture::decode(&file.path, body, cx))
                        .await
                        .ok()
                } else {
                    cx.background_spawn(async move {
                        let extension = file.path.rsplit('.').next().unwrap_or("mp4");
                        let temp = TempMedia::new(&body, extension).ok()?;
                        let (image, _) = media::video_thumbnail(temp.path(), 80).ok()?;
                        Some(image)
                    })
                    .await
                };
                this.update(cx, |this, cx| {
                    this.thumbs.insert(key, thumb);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn go(&mut self, key: String, cx: &mut App) {
        self.store.open_attachment(key, cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.files().map(|(k, _)| k.clone()).collect();
        let at = self
            .open
            .as_ref()
            .and_then(|o| keys.iter().position(|k| *k == o.key));
        if let Some(at) = at {
            let next = (at as isize + by).rem_euclid(keys.len() as isize) as usize;
            self.go(keys[next].clone(), cx);
        }
    }

    /// The arrows step through the files and Escape goes back to the list,
    /// unless something is being typed or a layer is over the page.
    fn key(&mut self, event: &KeystrokeEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let typing = event.context_stack.iter().any(|c| c.contains("Input"));
        if self.open.is_none()
            || typing
            || event.keystroke.modifiers.modified()
            || ui::overlay::any_open(window, cx)
        {
            return false;
        }
        match event.keystroke.key.as_str() {
            "left" => self.step(-1, cx),
            "right" => self.step(1, cx),
            "escape" => self.go(String::new(), cx),
            _ => return false,
        }
        true
    }

    fn fitted(&self, image: &RenderImage, zoom: f32) -> f32 {
        let size = image.size(0);
        let room = |length: Pixels| f32::from(length) / zoom - 2.0 * INSET;
        let (w, h) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
        (room(self.stage.size.width) / w)
            .min(room(self.stage.size.height) / h)
            .min(1.0)
    }

    pub fn zoom_by(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(Open {
            body: Body::Image(image),
            ..
        }) = &self.open
        else {
            return;
        };
        let now = self
            .zoom
            .unwrap_or_else(|| self.fitted(image, cx.theme().zoom()));
        let next = if direction > 0 {
            STOPS.iter().find(|s| **s > now + 0.01)
        } else {
            STOPS.iter().rev().find(|s| **s < now - 0.01)
        };
        if let Some(next) = next {
            self.zoom = Some(*next);
            cx.notify();
        }
    }

    pub fn show_code(&mut self, code: bool, cx: &mut Context<Self>) {
        self.code = code;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    /// The player of the video on screen.
    pub fn player_view(&self) -> Option<&Entity<VideoView>> {
        match &self.open {
            Some(Open {
                body: Body::Video(view, _),
                ..
            }) => Some(view),
            _ => None,
        }
    }

    /// Starts or pauses the video on screen.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        if let Some(Open {
            body: Body::Video(view, _),
            ..
        }) = &self.open
        {
            view.update(cx, |v, _| v.toggle());
        }
    }

    /// Saves the text the session holds, or the file the harness stored.
    fn download(&self, file: &Attached, cx: &mut Context<Self>) {
        let name = file_name(&file.path).to_owned();
        match &file.file {
            None => {
                let content = file.content.clone().unwrap_or_default();
                parts::save(&self.store, &name, content.into_bytes(), cx);
            }
            Some(stored) => {
                let got = picture::fetch(&self.store, picture::Source::Stored(stored.clone()), cx);
                let store = self.store.clone();
                cx.spawn(async move |_, cx| match got.await {
                    Ok(body) => cx.update(|cx| parts::save(&store, &name, body, cx)),
                    Err(e) => cx.update(|cx| store.toast(&e, ToastKind::Error, false, cx)),
                })
                .detach();
            }
        }
    }

    fn open_outside(&mut self, cx: &mut Context<Self>) {
        if let Some(Open {
            body: Body::Pdf(_, bytes),
            ..
        }) = &self.open
        {
            let bytes = bytes.clone();
            self.hand_over(&bytes, "pdf", cx);
        }
    }

    /// Opens a copy in the application the system picks for this extension.
    fn hand_over(&mut self, bytes: &[u8], extension: &str, cx: &mut Context<Self>) {
        match TempMedia::new(bytes, extension) {
            Ok(temp) => {
                cx.open_with_system(temp.path());
                self.handed = Some(temp);
            }
            Err(e) => {
                let message = format!("The file could not be opened: {e}");
                self.store.toast(&message, ToastKind::Error, false, cx);
            }
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.groups.is_empty() {
            return EmptyState::new(
                Icon::FileDoc,
                "Nothing attached yet",
                "Files you attach in this session show here.",
            )
            .into_any_element();
        }
        let t = cx.theme();
        let (muted, ink_2) = (t.muted, t.text_2);
        let mut rows: Vec<AnyElement> = Vec::new();
        for group in &self.groups {
            rows.push(
                text(11.5)
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .px(u(16.0))
                    .pt(u(14.0))
                    .pb(u(6.0))
                    .text_color(muted)
                    .child(div().medium().text_color(ink_2).child("Your message"))
                    .children(group.at.map(|at| {
                        div()
                            .mono(cx)
                            .text_size(u(10.5))
                            .child(state::format::time_of(at))
                    }))
                    .into_any_element(),
            );
            for (key, file) in &group.files {
                rows.push(self.row(key, file, cx));
            }
        }
        div()
            .relative()
            .flex_1()
            .min_h(gpui::px(0.0))
            .child(
                ui::Scroll::new("att-list")
                    .handle(&self.scroll)
                    .child(div().pt(u(6.0)).pb(u(20.0)).children(rows)),
            )
            .into_any_element()
    }

    fn row(&self, key: &str, file: &Attached, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (ink, ink_2, muted, hair, sunk) = (t.text, t.text_2, t.muted, t.hair, t.surface_2);
        let (scrim, on_dark) = (t.scrim_3, t.on_dark);
        let kind = preview_kind(&file.path, Some(&file.kind));
        let thumb = self.thumbs.get(key).and_then(Option::as_ref);
        let mut frame = div()
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(u(40.0))
            .overflow_hidden()
            .border_1()
            .border_color(hair)
            .rounded(u(8.0))
            .bg(sunk)
            .text_color(ink_2);
        frame = match thumb {
            Some(image) => frame.child(
                img(ImageSource::Render(image.clone()))
                    .size_full()
                    .rounded(u(7.0))
                    .object_fit(ObjectFit::Cover),
            ),
            None => frame.child(file_icon(&file.path).size(18.0)),
        };
        if kind == PreviewKind::Video && thumb.is_some() {
            frame = frame.child(
                div()
                    .absolute()
                    .left(u(3.0))
                    .bottom(u(3.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(u(14.0))
                    .rounded_full()
                    .bg(scrim)
                    .child(Icon::Play.size(7.0).color(on_dark)),
            );
        }
        let group = SharedString::from(format!("att-{key}"));
        let selector = format!("attachments.tile:{key}");
        let open = key.to_owned();
        let has_bytes = file.file.is_some() || file.content.as_ref().is_some_and(|c| !c.is_empty());
        let saved = file.clone();
        let line = |size: f32| {
            text(size)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
        };
        div()
            .group(group.clone())
            .flex()
            .items_center()
            .pr(u(10.0))
            .hover(move |s| s.bg(sunk))
            .child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(u(12.0))
                    .py(u(6.0))
                    .pl(u(16.0))
                    .cursor_pointer()
                    .child(frame)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                line(13.0)
                                    .text_color(ink)
                                    .child(file_name(&file.path).to_owned()),
                            )
                            .child(line(11.0).mono(cx).text_color(muted).child(about(file))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.go(open.clone(), cx))),
            )
            .when(has_bytes, |d| {
                d.child(
                    div().invisible().group_hover(group, |s| s.visible()).child(
                        IconButton::new(
                            SharedString::from(format!("att-dl-{key}")),
                            Icon::DownloadSimple,
                            "Download",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.download(&saved, cx))),
                    ),
                )
            })
            .into_any_element()
    }

    fn head(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        let t = cx.theme();
        let (ink, ink_2, muted, border, sunk) = (t.text, t.text_2, t.muted, t.border, t.surface_2);
        let content = open.file.content.clone().unwrap_or_default();
        let textual = matches!(open.kind, PreviewKind::Text | PreviewKind::Markdown);
        let mut sub = about(&open.file);
        if textual {
            let lines = if content.is_empty() {
                0
            } else {
                content
                    .strip_suffix('\n')
                    .unwrap_or(&content)
                    .split('\n')
                    .count()
            };
            sub += &format!(" · {lines} lines");
        }
        match &open.body {
            Body::Image(image) => {
                let size = image.size(0);
                sub += &format!(" · {} × {}", size.width.0, size.height.0);
            }
            Body::Video(view, _) => {
                if let Some(facts) = view.read(cx).facts() {
                    sub += &format!(" · {}", facts.label());
                }
            }
            _ => {}
        }
        let at = self.files().position(|(k, _)| *k == open.key).unwrap_or(0);
        let count = self.files().count();
        let button =
            |name: &'static str, icon, label: &'static str| IconButton::new(name, icon, label);
        let mut buttons = div().flex().flex_shrink_0().items_center().gap(u(2.0));
        if let Body::Image(_) = open.body {
            let zoom = self
                .zoom
                .map_or_else(|| "Fit".to_owned(), |z| format!("{}%", (z * 100.0).round()));
            buttons = buttons
                .child(
                    button("zoom-out", Icon::MagnifyingGlassMinus, "Zoom out")
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_by(-1, cx))),
                )
                .child(
                    text(11.5)
                        .id("zoom-fit")
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_w(u(44.0))
                        .h(u(26.0))
                        .rounded(u(7.0))
                        .mono(cx)
                        .text_color(ink_2)
                        .cursor_pointer()
                        .hover(move |s| s.bg(sunk).text_color(ink))
                        .child(zoom)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.zoom = None;
                            cx.notify();
                        })),
                )
                .child(
                    div().debug_selector(|| "attachments.zoom_in".into()).child(
                        button("zoom-in", Icon::MagnifyingGlassPlus, "Zoom in")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom_by(1, cx))),
                    ),
                );
        }
        if open.kind == PreviewKind::Markdown {
            let code = self.code;
            let (icon, label) = if code {
                (Icon::Eye, "Preview")
            } else {
                (Icon::Code, "Code")
            };
            buttons = buttons.child(
                div()
                    .debug_selector(|| "attachments.view_toggle".into())
                    .child(
                        button("att-view", icon, label)
                            .on_click(cx.listener(move |this, _, _, cx| this.show_code(!code, cx))),
                    ),
            );
        }
        if textual && !content.is_empty() {
            buttons = buttons.child(CopyButton::new("att-copy", content.clone(), "Copy"));
        }
        if let Body::Pdf(..) = open.body {
            buttons = buttons.child(
                button("att-outside", Icon::ArrowSquareOut, "Open externally")
                    .on_click(cx.listener(|this, _, _, cx| this.open_outside(cx))),
            );
        }
        if open.file.file.is_some() || !content.is_empty() {
            let file = open.file.clone();
            buttons = buttons.child(
                button("att-download", Icon::DownloadSimple, "Download")
                    .on_click(cx.listener(move |this, _, _, cx| this.download(&file, cx))),
            );
        }
        if count > 1 {
            buttons = buttons
                .child(div().w(u(1.0)).h(u(16.0)).mx(u(4.0)).bg(border))
                .child(
                    button("att-prev", Icon::CaretLeft, "Previous")
                        .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                )
                .child(
                    text(11.0)
                        .mono(cx)
                        .text_color(muted)
                        .child(format!("{}/{count}", at + 1)),
                )
                .child(
                    button("att-next", Icon::CaretRight, "Next")
                        .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                );
        }
        path_row(cx)
            .child(
                button("att-back", Icon::ArrowLeft, "All attachments")
                    .on_click(cx.listener(|this, _, _, cx| this.go(String::new(), cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(u(10.0))
                    .overflow_hidden()
                    .child(
                        text(12.5)
                            .flex_shrink_0()
                            .max_w(gpui::relative(0.6))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(file_name(&open.file.path).to_owned()),
                    )
                    .child(
                        text(11.0)
                            .mono(cx)
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(muted)
                            .child(sub),
                    ),
            )
            .child(buttons)
            .into_any_element()
    }

    fn image(&mut self, image: Arc<RenderImage>, cx: &mut Context<Self>) -> AnyElement {
        let size = image.size(0);
        let t = cx.theme();
        let (hair, sunk) = (t.hair, t.surface_2);
        let scale = self
            .zoom
            .unwrap_or_else(|| self.fitted(&image, t.zoom()).max(0.0));
        let zoomed = self.zoom.is_some();
        // What shows through transparent parts, and through the hairline edge.
        let squares = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let seen = bounds.intersect(&window.content_mask().bounds);
                let cell = gpui::px(7.0 * f32::from(window.rem_size()) / 16.0);
                let index = |at: gpui::Pixels| (f32::from(at) / f32::from(cell)).max(0.0) as i32;
                for row in index(seen.top() - bounds.top())..=index(seen.bottom() - bounds.top()) {
                    let first = index(seen.left() - bounds.left());
                    for column in first..=index(seen.right() - bounds.left()) {
                        if (row + column) % 2 != 0 {
                            continue;
                        }
                        let origin =
                            bounds.origin + gpui::point(cell * column as f32, cell * row as f32);
                        let square = gpui::Bounds::new(origin, gpui::size(cell, cell));
                        window.paint_quad(gpui::fill(square.intersect(&bounds), hair));
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let inner = |side: i32| u((side as f32 * scale - 2.0).max(0.0));
        let picture = div()
            .relative()
            .flex_shrink_0()
            .bg(sunk)
            .border_1()
            .border_color(hair)
            .overflow_hidden()
            .when(!zoomed, |d| d.rounded(u(8.0)))
            .child(squares)
            .child(
                img(ImageSource::Render(image))
                    .relative()
                    .w(inner(size.width.0))
                    .h(inner(size.height.0))
                    .when(!zoomed, |d| d.rounded(u(7.0))),
            );
        div()
            .relative()
            .flex_1()
            .min_h(gpui::px(0.0))
            .child(self.measure(cx))
            .child(
                div()
                    .id("att-image")
                    .flex()
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .p(u(INSET))
                    .cursor_pointer()
                    .when(!zoomed, |d| d.items_center().justify_center())
                    .when(zoomed, |d| d.items_start())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = this.zoom.is_none().then_some(1.0);
                        cx.notify();
                    }))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                        if e.modifiers.control || e.modifiers.platform {
                            let turned = f32::from(e.delta.pixel_delta(window.line_height()).y);
                            if turned != 0.0 {
                                this.zoom_by(if turned > 0.0 { 1 } else { -1 }, cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
                    .child(picture),
            )
            .into_any_element()
    }

    /// Records the box the preview has to fit in.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        canvas(
            move |bounds, _, cx| {
                this.update(cx, |this, cx| {
                    if this.stage != bounds {
                        this.stage = bounds;
                        cx.notify();
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The video in a box of its own shape, over its controls.
    fn video(&mut self, view: Entity<VideoView>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (paper, scrim, on_dark, zoom) = (t.paper, t.scrim_3, t.on_dark, t.zoom());
        if view.read(cx).failed() {
            return div().flex_1().child(view).into_any_element();
        }
        let radius = theme::zoomed(10.0, cx);
        view.update(cx, |v, _| {
            v.set_frame(Frame {
                radii: gpui::Corners::all(radius),
                behind: paper,
            })
        });
        let (facts, playing) = {
            let v = view.read(cx);
            (v.facts(), v.playing())
        };
        let (w, h) = facts.map_or((640.0, 360.0), |f| {
            (f.width.max(1) as f32, f.height.max(1) as f32)
        });
        let room_w = f32::from(self.stage.size.width) / zoom - 2.0 * INSET;
        // The controls, the gap over them and the padding share the height.
        let room_h = f32::from(self.stage.size.height) / zoom - 2.0 * INSET - 42.0;
        let scale = (room_w / w).min(room_h / h).clamp(0.0, 1.0);
        let toggled = view.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(gpui::px(0.0))
            .justify_center()
            .gap(u(10.0))
            .p(u(INSET))
            .child(self.measure(cx))
            .child(
                div().flex().justify_center().child(
                    div()
                        .relative()
                        .w(u(w * scale))
                        .h(u(h * scale))
                        .child(view.clone())
                        .child(
                            div()
                                .id("att-frame")
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .occlude()
                                .when(!playing, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(u(48.0))
                                            .rounded_full()
                                            .bg(scrim)
                                            .child(Icon::Play.size(19.0).color(on_dark)),
                                    )
                                })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    toggled.update(cx, |v, _| v.toggle());
                                    cx.notify();
                                })),
                        ),
                ),
            )
            .child(self.controls(view, cx))
            .into_any_element()
    }

    fn controls(&mut self, view: Entity<VideoView>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme();
        let (ink, ink_2, border, mode) = (t.text, t.text_2, t.border, t.mode);
        let ((now, length), playing, muted) = {
            let v = view.read(cx);
            (v.position(), v.playing(), v.muted())
        };
        let done = if length > 0.0 {
            (now / length).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let clock = |s: f64| format!("{}:{:02}", s as u64 / 60, s as u64 % 60);
        let (icon, label) = if playing {
            (Icon::Pause, "Pause")
        } else {
            (Icon::Play, "Play")
        };
        let (sound, sound_label) = if muted {
            (Icon::SpeakerSlash, "Unmute")
        } else {
            (Icon::SpeakerHigh, "Mute")
        };
        let (toggled, silenced, sought) = (view.clone(), view.clone(), view);
        let track = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let seek = move |x: gpui::Pixels, view: &Entity<VideoView>, cx: &mut gpui::App| {
                    let at = f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.0);
                    view.update(cx, |v, cx| v.seek(at as f64, cx));
                };
                let held = std::rc::Rc::new(std::cell::Cell::new(false));
                let (down, moved, up) = (sought.clone(), sought.clone(), held.clone());
                let (start, follow) = (held.clone(), held);
                window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, _, cx| {
                    if phase.bubble() && bounds.contains(&e.position) {
                        start.set(true);
                        seek(e.position.x, &down, cx);
                    }
                });
                // The drag is followed from the press, wherever the pointer goes.
                window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, _, cx| {
                    let pressed = e.pressed_button == Some(gpui::MouseButton::Left);
                    if phase.bubble() && pressed && (follow.get() || bounds.contains(&e.position)) {
                        follow.set(true);
                        seek(e.position.x, &moved, cx);
                    }
                });
                window.on_mouse_event(move |_: &gpui::MouseUpEvent, _, _, _| up.set(false));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let line = || {
            div()
                .absolute()
                .left_0()
                .top(u(7.5))
                .h(u(3.0))
                .rounded(u(3.0))
        };
        text(11.5)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(u(10.0))
            .h(u(32.0))
            .mono(cx)
            .text_color(ink_2)
            .child(div().debug_selector(|| "attachments.play".into()).child(
                IconButton::new("att-play", icon, label).on_click(cx.listener(
                    move |_, _, _, cx| {
                        toggled.update(cx, |v, _| v.toggle());
                        cx.notify();
                    },
                )),
            ))
            .child(clock(now))
            .child(
                div()
                    .group("att-track")
                    .relative()
                    .flex_1()
                    .h(u(18.0))
                    .cursor_pointer()
                    .child(line().w_full().bg(border))
                    .child(line().w(gpui::relative(done)).bg(mode))
                    .child(
                        div()
                            .absolute()
                            .top(u(3.5))
                            .left(gpui::relative(done))
                            .ml(u(-5.5))
                            .size(u(11.0))
                            .rounded_full()
                            .bg(ink)
                            .opacity(0.0)
                            .group_hover("att-track", |s| s.opacity(1.0)),
                    )
                    .child(track),
            )
            .child(clock(length))
            .child(
                IconButton::new("att-mute", sound, sound_label).on_click(cx.listener(
                    move |_, _, _, cx| {
                        silenced.update(cx, |v, cx| v.set_muted(!muted, cx));
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }

    fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        let file = open.file.clone();
        let kind = open.kind;
        let column = || div().flex().flex_col().flex_1().min_h(gpui::px(0.0));
        match &open.body {
            Body::Loading => div().flex_1().into_any_element(),
            Body::Failed(e) => wait(e.clone(), cx).into_any_element(),
            Body::Image(image) => {
                let image = image.clone();
                self.image(image, cx)
            }
            Body::Video(view, _) => {
                let view = view.clone();
                self.video(view, cx)
            }
            Body::Pdf(view, _) => column().child(view.clone()).into_any_element(),
            Body::Text => {
                let content = file.content.unwrap_or_default();
                if kind == PreviewKind::Markdown && !self.code {
                    let key = open.key.clone();
                    if self.prose.as_ref().is_none_or(|(k, _)| *k != key) {
                        let state = cx.new(ProseState::new);
                        state.update(cx, |s, cx| s.set_text(content, false, cx));
                        self.prose = Some((key, state));
                    }
                    let prose = self.prose.as_ref().map(|(_, state)| {
                        div()
                            .debug_selector(|| "dock.prose".into())
                            .px(u(24.0))
                            .pt(u(16.0))
                            .pb(u(18.0))
                            .child(Prose::new(state).on_action(parts::follow(self.store.clone())))
                    });
                    column()
                        .child(
                            ui::Scroll::new("att-markdown")
                                .handle(&self.scroll)
                                .children(prose),
                        )
                        .into_any_element()
                } else {
                    let key = format!("att:{}", open.key);
                    let language = code::language_of_path(&file.path);
                    let doc = code::cached(key.clone(), content.len() as u64, cx, || {
                        code::Doc::source(&content, language)
                    });
                    column()
                        .child(
                            code::SourceView::new(SharedString::from(key), doc)
                                .handle(&self.scroll),
                        )
                        .into_any_element()
                }
            }
            Body::Other => {
                let name = file_kind(&file.path);
                let stored = file.file.is_some();
                let t = cx.theme();
                let (ink, border, sunk) = (t.text, t.border, t.surface_2);
                let mut empty = EmptyState::new(
                    Icon::FileDoc,
                    format!("No preview for {name} files"),
                    "It was sent to the model as it is. Download it to open it in the app that made it.",
                );
                if stored {
                    empty = empty.child(
                        div().child(
                            text(12.5)
                                .id("att-save")
                                .flex()
                                .items_center()
                                .gap(u(7.0))
                                .h(u(30.0))
                                .mt(u(8.0))
                                .px(u(12.0))
                                .border(u(1.0))
                                .border_color(border)
                                .rounded(u(9.0))
                                .text_color(ink)
                                .cursor_pointer()
                                .hover(move |s| s.bg(sunk))
                                .child(Icon::DownloadSimple.size(14.0).color(ink))
                                .child("Download")
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.download(&file, cx)),
                                ),
                        ),
                    );
                }
                column().child(empty).into_any_element()
            }
        }
    }
}

fn about(file: &Attached) -> String {
    let mut parts = vec![file_kind(&file.path)];
    if file.bytes > 0 {
        parts.push(size_label(file.bytes));
    }
    if file.refused.is_some() {
        parts.push("Not sent".to_owned());
    }
    parts.join(" · ")
}

/// The menu of an attached file the harness stored.
fn stored_items(
    pane: &WeakEntity<AttachmentsPane>,
    store: &Store,
    file: &Attached,
) -> Vec<MenuItem> {
    let Some(stored) = file.file.clone() else {
        return Vec::new();
    };
    let mut items = Vec::new();
    if preview_kind(&file.path, Some(&file.kind)) == PreviewKind::Image {
        let (store, stored, path) = (store.clone(), stored.clone(), file.path.clone());
        items.push(MenuItem::new("Copy image", Icon::Copy, move |_, cx| {
            picture::copy(&store, picture::Source::Stored(stored.clone()), &path, cx)
        }));
    }
    let (pane, store, path) = (pane.clone(), store.clone(), file.path.clone());
    items.push(MenuItem::new(
        "Open externally",
        Icon::ArrowSquareOut,
        move |_, cx| {
            let got = picture::fetch(&store, picture::Source::Stored(stored.clone()), cx);
            let extension = Path::new(&path)
                .extension()
                .map_or_else(String::new, |e| e.to_string_lossy().into_owned());
            let (pane, store) = (pane.clone(), store.clone());
            cx.spawn(async move |cx| match got.await {
                Ok(body) => {
                    let _ = pane.update(cx, |p, cx| p.hand_over(&body, &extension, cx));
                }
                Err(e) => cx.update(|cx| store.toast(&e, ToastKind::Error, false, cx)),
            })
            .detach();
        },
    ));
    items
}

impl Render for AttachmentsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.open.is_none() {
            return section(cx).child(self.list(cx));
        }
        let refused = self.open.as_ref().and_then(|o| o.file.refused.clone());
        let head = self.head(cx);
        let body = self.body(cx);
        let menu = self.open.as_ref().map(|o| o.file.clone());
        let (pane, store) = (cx.weak_entity(), self.store.clone());
        let body = div()
            .id("att-body")
            .debug_selector(|| "attachment.body".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(gpui::px(0.0))
            .when_some(menu, |d, file| {
                d.context_items(move |_, _| stored_items(&pane, &store, &file))
            })
            .child(body);
        section(cx)
            .child(head)
            .children(refused.map(|why| note(format!("Not sent: {why}"), cx)))
            .child(body)
    }
}
