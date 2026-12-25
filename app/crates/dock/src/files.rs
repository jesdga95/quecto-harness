//! The files section: the tabs of what was opened, the project's folders, and
//! one file drawn as its preview or its source.

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    rc::Rc,
    sync::Arc,
};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, ImageSource, ObjectFit, RenderImage,
    ScrollHandle, SharedString, Subscription, UniformListScrollHandle, Window, div, img, px,
    uniform_list,
};
use media::{Drawing, PageView};
use state::{
    Store,
    artifacts::{Artifact, ArtifactKind},
    client::{
        FileAction,
        protocol::{DirEntry, FileKind},
    },
    files::{Preview, preview_of},
    format::file_name,
    notices::ToastKind,
};
use text::{Prose, ProseState};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{ContextMenuExt as _, CopyButton, Icon, IconButton, MenuItem, Spinner};

use crate::crumbs::crumbs;
use crate::parts::{self, file_icon, note, path_row, section, text, wait};
use crate::picture;

/// A browser row: 8 above and below a line of 14px text.
const ROW: f32 = 37.0;

struct Picture {
    path: String,
    run: u64,
    shown: Option<Result<Arc<RenderImage>, String>>,
}

pub struct FilesPane {
    store: Store,
    /// The file on screen; none while the folder is.
    shown: Option<Artifact>,
    /// The open tabs, without their sources.
    tabs: Vec<Artifact>,
    /// The reader asked for the source rather than the preview.
    code: bool,
    /// Bumped to draw a page again from the start.
    run: u64,
    page: Option<((String, u64), Entity<PageView>)>,
    drawing: Option<((String, u64), Entity<Drawing>)>,
    prose: Option<(String, Entity<ProseState>)>,
    picture: Option<Picture>,
    /// Paths asked of the harness and not yet answered.
    asked: HashSet<(String, String)>,
    listed: Option<String>,
    source: ScrollHandle,
    list: UniformListScrollHandle,
    tab_scroll: ScrollHandle,
    _watch: [Subscription; 3],
}

impl FilesPane {
    pub fn new(store: Store, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = [
            cx.observe(&store.dock, |this, _, cx| this.refresh(cx)),
            cx.observe(&store.session, |this, _, cx| this.refresh(cx)),
            cx.observe(&store.app, |this, _, cx| this.refresh(cx)),
        ];
        let mut this = Self {
            store,
            shown: None,
            tabs: Vec::new(),
            code: false,
            run: 0,
            page: None,
            drawing: None,
            prose: None,
            picture: None,
            asked: HashSet::new(),
            listed: None,
            source: ScrollHandle::new(),
            list: UniformListScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            _watch: watch,
        };
        this.refresh(cx);
        this
    }

    /// The handle of whatever scrolls, for a caller that reads its position.
    pub fn scroll_offset(&self) -> f32 {
        if self.shown.is_some() {
            -f32::from(self.source.offset().y)
        } else {
            -f32::from(self.list.0.borrow().base_handle.offset().y)
        }
    }

    /// A file on disk rather than a write still arriving.
    fn on_disk(a: &Artifact) -> bool {
        !a.path.is_empty() && !a.from_write
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let list = self.store.artifacts(cx);
        let dock = self.store.dock.read(cx);
        let browsing = dock.artifact_id.is_empty();
        let id = dock.artifact_id.clone();
        self.tabs = dock
            .tabs
            .iter()
            .filter_map(|t| list.iter().find(|a| &a.id == t))
            .map(|a| Artifact {
                source: String::new(),
                ..a.clone()
            })
            .collect();
        let shown = (!browsing)
            .then(|| {
                list.iter()
                    .find(|a| a.id == id)
                    .or_else(|| list.last())
                    .cloned()
            })
            .flatten();
        if shown.as_ref().map(|a| &a.id) != self.shown.as_ref().map(|a| &a.id) {
            self.source = ScrollHandle::new();
        }
        self.shown = shown;

        let session = self.store.session.read(cx).id.clone();
        if session.is_empty() {
            cx.notify();
            return;
        }
        if let Some(a) = self.shown.as_ref().filter(|a| Self::on_disk(a)) {
            let dock = self.store.dock.read(cx);
            if !dock.files.contains_key(&a.path)
                && !dock.file_errors.contains_key(&a.path)
                && self.asked.insert((session.clone(), a.path.clone()))
            {
                let path = a.path.clone();
                let store = self.store.clone();
                cx.defer(move |cx| store.load_file(&path, false, cx));
            }
        }
        let dock = self.store.dock.read(cx);
        if browsing
            && dock.browse_dir.is_none()
            && dock.browse_error.is_empty()
            && self.listed.as_ref() != Some(&session)
        {
            self.listed = Some(session);
            let store = self.store.clone();
            cx.defer(move |cx| store.browse(String::new(), cx));
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match &self.shown {
            None => {
                let path = self
                    .store
                    .dock
                    .read(cx)
                    .browse_dir
                    .as_ref()
                    .map_or_else(String::new, |d| d.path.clone());
                self.store.browse(path, cx);
            }
            Some(a) => {
                if !a.path.is_empty() {
                    self.store.load_file(&a.path, true, cx);
                }
                self.run += 1;
                cx.notify();
            }
        }
    }

    fn download(&self, cx: &mut App) {
        let Some(a) = &self.shown else { return };
        let given = file_name(if a.path.is_empty() { &a.name } else { &a.path });
        let name = if given.is_empty() {
            let stem: String = a
                .title
                .chars()
                .filter(|c| c.is_alphanumeric() || " ._-".contains(*c))
                .collect();
            let (kind, ext) = match a.kind {
                ArtifactKind::Svg => ("svg", "svg"),
                _ => ("page", "html"),
            };
            let stem = stem.trim();
            format!("{}.{ext}", if stem.is_empty() { kind } else { stem })
        } else {
            given.to_owned()
        };
        parts::save(&self.store, &name, a.source.clone().into_bytes(), cx);
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let (hair, head, page, ink, muted, sunk) =
            (t.hair, t.head, t.page, t.text, t.muted, t.surface_2);
        let brace = t.spin_run;
        let browsing = self.shown.is_none();
        let store = self.store.clone();
        let home = div()
            .id("dock-home")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(u(40.0))
            .h_full()
            .border_r(u(1.0))
            .border_color(hair)
            .cursor_pointer()
            .text_color(if browsing { ink } else { muted })
            .when(browsing, |d| d.bg(page))
            .hover(move |s| s.text_color(ink))
            .child(Icon::Folder.size(15.0))
            .on_click(move |_, _, cx| store.browse(String::new(), cx));
        let shown = self.shown.as_ref().map(|a| a.id.as_str());
        let tabs = self.tabs.iter().map(|a| {
            let on = shown == Some(a.id.as_str());
            let id = a.id.clone();
            let (open, close) = (self.store.clone(), self.store.clone());
            let (open_id, close_id) = (id.clone(), id.clone());
            let icon = if !a.path.is_empty() {
                file_icon(&a.path)
            } else {
                match a.kind {
                    ArtifactKind::Svg => Icon::PenNib,
                    ArtifactKind::Page => Icon::Browser,
                    _ => Icon::FileCode,
                }
            };
            let group = SharedString::from(format!("tab-{id}"));
            let name = format!("dock.tab:{id}");
            let x_name = format!("dock.tab_close:{id}");
            div()
                .group(group.clone())
                .flex()
                .flex_shrink_0()
                .items_center()
                .max_w(u(200.0))
                .h_full()
                .border_r(u(1.0))
                .border_color(hair)
                .text_color(if on { ink } else { muted })
                .when(on, |d| d.bg(page))
                .hover(move |s| s.text_color(ink))
                .child(
                    text(12.5)
                        .id(SharedString::from(name.clone()))
                        .debug_selector(move || name.clone())
                        .flex()
                        .items_center()
                        .gap(u(7.0))
                        .min_w_0()
                        .h_full()
                        .pl(u(12.0))
                        .pr(u(6.0))
                        .cursor_pointer()
                        .child(icon.size(14.0))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(a.title.clone()),
                        )
                        .when(!a.complete, |d| {
                            d.child(
                                Spinner::new(SharedString::from(format!("spin-{id}"))).color(brace),
                            )
                        })
                        .on_click(move |_, _, cx| open.show_artifact(&open_id, cx)),
                )
                .child(
                    div()
                        .id(SharedString::from(x_name.clone()))
                        .debug_selector(move || x_name.clone())
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(u(18.0))
                        .mr(u(6.0))
                        .rounded(u(5.0))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(sunk).text_color(ink))
                        .when(!on, |d| d.invisible().group_hover(group, |s| s.visible()))
                        .child(Icon::X.size(12.0))
                        .on_click(move |_, _, cx| close.close_tab(&close_id, cx)),
                )
        });
        div()
            .flex()
            .flex_shrink_0()
            .h(u(36.0))
            .border_b(u(1.0))
            .border_color(hair)
            .bg(head)
            .child(home)
            .child(
                div()
                    .id("dock-tabs")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs.collect::<Vec<_>>()),
            )
    }

    fn crumb_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme();
        let (ink, muted) = (t.text, t.muted);
        let dock = self.store.dock.read(cx);
        let root = dock
            .browse_dir
            .as_ref()
            .map(|d| d.root.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| self.store.app.read(cx).project_path.clone());
        let root = root.trim_end_matches('/').to_owned();
        let browsing = self.shown.is_none();
        let row = text(12.5)
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(muted);
        let sep = || div().flex_shrink_0().px(u(5.0)).child("/");
        let rel = match &self.shown {
            None => dock.browse_dir.as_ref().map_or("", |d| d.path.as_str()),
            Some(a) if !a.path.is_empty() => a.path.as_str(),
            Some(a) => {
                return row
                    .child(div().flex_shrink_0().child("From a reply"))
                    .child(sep())
                    .child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .overflow_hidden()
                            .text_color(ink)
                            .child(a.title.clone()),
                    );
            }
        };
        let (label, list) = crumbs(&root, rel);
        let link = |name: String, label: String, path: String, last: bool| {
            let store = self.store.clone();
            let selector = name.clone();
            div()
                .id(SharedString::from(name))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .cursor_pointer()
                .when(last, |d| {
                    d.flex_shrink(1.0)
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(ink)
                })
                .hover(move |s| s.text_color(ink).underline())
                .child(label)
                .on_click(move |_, _, cx| store.browse(path.clone(), cx))
        };
        let mut row = row.child(link(
            "dock.crumb:".into(),
            label,
            String::new(),
            list.is_empty(),
        ));
        for step in list {
            row = row.child(sep());
            if step.gap {
                row = row.child(div().flex_shrink_0().child("…")).child(sep());
            }
            row = if step.last && !browsing {
                row.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(ink)
                        .child(step.name),
                )
            } else {
                row.child(link(
                    format!("dock.crumb:{}", step.path),
                    step.name,
                    step.path,
                    step.last,
                ))
            };
        }
        row
    }

    fn listing(&self, cx: &mut Context<Self>) -> AnyElement {
        let dock = self.store.dock.read(cx);
        if !dock.browse_error.is_empty() {
            return wait(dock.browse_error.clone(), cx).into_any_element();
        }
        let Some(dir) = &dock.browse_dir else {
            return wait("Reading the folder", cx).into_any_element();
        };
        if dir.entries.is_empty() {
            return wait("This folder is empty.", cx).into_any_element();
        }
        let folder = dir.path.clone();
        let entries: Rc<Vec<DirEntry>> = Rc::new(dir.entries.clone());
        let store = self.store.clone();
        uniform_list("dock-entries", entries.len(), move |range, _, cx| {
            range
                .map(|i| entry_row(&store, &folder, &entries[i], cx))
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.list)
        .flex_1()
        .min_h(px(0.0))
        .px(u(10.0))
        .pt(u(8.0))
        .pb(u(16.0))
        .into_any_element()
    }

    /// The source view, with the line a link asked for marked.
    fn source_view(&mut self, a: &Artifact, source: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = if a.path.is_empty() { &a.name } else { &a.path };
        let mut hash = DefaultHasher::new();
        source.hash(&mut hash);
        let language = code::language_of_path(name);
        let doc = code::cached(format!("dock:{}", a.id), hash.finish(), cx, || {
            code::Doc::source(source, language)
        });
        let line = self.asked_line(a, cx);
        code::SourceView::new(SharedString::from(format!("source-{}", a.id)), doc)
            .mark(line)
            .follow(!a.complete && line == 0)
            .handle(&self.source)
            .into_any_element()
    }

    fn asked_line(&self, a: &Artifact, cx: &App) -> i64 {
        let dock = self.store.dock.read(cx);
        dock.mark
            .as_ref()
            .filter(|m| !a.path.is_empty() && m.path == a.path)
            .map_or(0, |m| m.line)
    }

    fn picture_view(&mut self, a: &Artifact, cx: &mut Context<Self>) -> AnyElement {
        let stale = self
            .picture
            .as_ref()
            .is_none_or(|p| p.path != a.path || p.run != self.run);
        if stale {
            let (path, run) = (a.path.clone(), self.run);
            self.picture = Some(Picture {
                path: path.clone(),
                run,
                shown: None,
            });
            let source = picture::Source::Project {
                session: self.store.session.read(cx).id.clone(),
                path: path.clone(),
            };
            let got = picture::fetch(&self.store, source, cx);
            cx.spawn(async move |this, cx| {
                let shown = match got.await {
                    Ok(body) => cx.update(|cx| picture::decode(&path, body, cx)).await,
                    Err(e) => Err(e),
                };
                this.update(cx, |this, cx| {
                    if let Some(p) = this
                        .picture
                        .as_mut()
                        .filter(|p| p.path == path && p.run == run)
                    {
                        p.shown = Some(shown);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        let page = cx.theme().page;
        let store = self.store.clone();
        let path = a.path.clone();
        div()
            .id("dock-paper")
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .bg(page)
            .context_items(move |_, _| image_items(&store, &path))
            .children(match self.picture.as_ref().and_then(|p| p.shown.as_ref()) {
                Some(Ok(image)) => Some(
                    div()
                        .absolute()
                        .top(u(20.0))
                        .left(u(20.0))
                        .right(u(20.0))
                        .bottom(u(20.0))
                        .child(
                            img(ImageSource::Render(image.clone()))
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element(),
                ),
                Some(Err(e)) => Some(wait(e.clone(), cx).into_any_element()),
                None => None,
            })
            .into_any_element()
    }

    /// The path row and the body under it.
    fn file(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = cx.theme();
        let page_bg = t.page;
        let mut out = Vec::new();
        let Some(a) = self.shown.clone() else {
            let store = self.clone_handle(cx);
            out.push(
                path_row(cx)
                    .child(self.crumb_row(cx))
                    .child(self.reload_button("List the folder again", store))
                    .into_any_element(),
            );
            out.push(self.listing(cx));
            return out;
        };

        let on_disk = Self::on_disk(&a);
        let dock = self.store.dock.read(cx);
        let file = on_disk.then(|| dock.files.get(&a.path)).flatten();
        let error = on_disk
            .then(|| dock.file_errors.get(&a.path))
            .flatten()
            .cloned();
        let waiting = on_disk && file.is_none() && error.is_none();
        let blank = match (&error, file.map(|f| (f.kind.clone(), f.path.clone()))) {
            (Some(e), _) => Some(e.clone()),
            (None, Some((FileKind::Binary, p))) => Some(format!(
                "{p} is a binary file, so there is nothing to show."
            )),
            (None, Some((FileKind::Large, p))) => Some(format!("{p} is too large to show here.")),
            _ if waiting => Some(format!("Reading {}", a.path)),
            _ => None,
        };
        let unreadable = error.is_some()
            || file.is_some_and(|f| !matches!(f.kind, FileKind::Text | FileKind::Image));
        let kind = a.kind;
        let big = kind == ArtifactKind::Page && a.source.len() > media::PAGE_LIMIT;
        let can_preview = !big
            && !unreadable
            && !waiting
            && matches!(
                kind,
                ArtifactKind::Svg | ArtifactKind::Page | ArtifactKind::Markdown
            );
        let preview = kind == ArtifactKind::Image
            || (self.asked_line(&a, cx) == 0 && can_preview && !self.code);

        let mut buttons = div().flex().flex_shrink_0().items_center().gap(u(2.0));
        if can_preview {
            let label = if preview { "Code" } else { "Preview" };
            let icon = if preview { Icon::Code } else { Icon::Eye };
            buttons = buttons.child(div().debug_selector(|| "dock.view_toggle".into()).child(
                IconButton::new("view-toggle", icon, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.code = preview;
                        // A marked line is let go once the preview is asked for.
                        if !preview {
                            this.store.dock.update(cx, |d, cx| {
                                d.mark = None;
                                cx.notify();
                            });
                        }
                        cx.notify();
                    },
                )),
            ));
        }
        if kind != ArtifactKind::Image && !unreadable && !waiting && !preview {
            buttons = buttons
                .child(CopyButton::new(
                    "copy-source",
                    a.source.clone(),
                    "Copy source",
                ))
                .child(
                    div().debug_selector(|| "dock.download".into()).child(
                        IconButton::new("download", Icon::DownloadSimple, "Download")
                            .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
                    ),
                );
        }
        if !a.path.is_empty() || (kind == ArtifactKind::Page && a.complete && preview) {
            let label = if a.path.is_empty() {
                "Run the page again"
            } else {
                "Read the file again"
            };
            let handle = self.clone_handle(cx);
            buttons = buttons.child(self.reload_button(label, handle));
        }
        out.push(
            path_row(cx)
                .child(self.crumb_row(cx))
                .child(buttons)
                .into_any_element(),
        );

        if let Some(message) = blank {
            out.push(wait(message, cx).into_any_element());
            return out;
        }
        if kind == ArtifactKind::Image && !a.path.is_empty() {
            out.push(self.picture_view(&a, cx));
            return out;
        }
        if !preview {
            if big {
                out.push(
                    note(
                        "This page is too large to run, so it is shown as its source.",
                        cx,
                    )
                    .into_any_element(),
                );
            }
            let source = a.source.clone();
            out.push(self.source_view(&a, &source, cx));
            return out;
        }
        let key = (a.id.clone(), self.run);
        match kind {
            ArtifactKind::Markdown => {
                if self.prose.as_ref().is_none_or(|(id, _)| *id != a.id) {
                    self.prose = Some((a.id.clone(), cx.new(ProseState::new)));
                }
                if let Some((_, state)) = &self.prose {
                    state.update(cx, |s, cx| {
                        if s.source().as_ref() != a.source {
                            s.set_text(a.source.clone(), !a.complete, cx);
                        }
                    });
                    out.push(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .child(
                                ui::Scroll::new("dock-markdown").handle(&self.source).child(
                                    div()
                                        .debug_selector(|| "dock.prose".into())
                                        .px(u(24.0))
                                        .pt(u(16.0))
                                        .pb(u(18.0))
                                        .child(
                                            Prose::new(state)
                                                .on_action(parts::follow(self.store.clone())),
                                        ),
                                ),
                            )
                            .into_any_element(),
                    );
                }
            }
            ArtifactKind::Svg => {
                if self.drawing.as_ref().is_none_or(|(k, _)| *k != key) {
                    self.drawing = Some((key, cx.new(Drawing::new)));
                }
                if let Some((_, view)) = &self.drawing {
                    view.update(cx, |d, cx| d.set_source(a.source.clone(), a.complete, cx));
                    out.push(
                        div()
                            .relative()
                            .flex_1()
                            .min_h(px(0.0))
                            .bg(page_bg)
                            .child(view.clone())
                            .into_any_element(),
                    );
                }
            }
            _ => {
                if self.page.as_ref().is_none_or(|(k, _)| *k != key) {
                    self.page = Some((key, cx.new(|cx| PageView::new(false, cx))));
                }
                if let Some((_, view)) = &self.page {
                    view.update(cx, |p, cx| p.set_source(a.source.clone(), a.complete, cx));
                    out.push(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .child(view.clone())
                            .into_any_element(),
                    );
                }
            }
        }
        out
    }

    fn clone_handle(&self, cx: &mut Context<Self>) -> gpui::WeakEntity<Self> {
        cx.entity().downgrade()
    }

    fn reload_button(&self, label: &'static str, this: gpui::WeakEntity<Self>) -> impl IntoElement {
        div().debug_selector(|| "dock.reload".into()).child(
            IconButton::new("reload", Icon::ArrowClockwise, label).on_click(move |_, _, cx| {
                this.update(cx, |this, cx| this.reload(cx)).ok();
            }),
        )
    }
}

fn size_label(bytes: i64) -> String {
    match bytes {
        ..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{} KB", (bytes as f64 / 1024.0).round()),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn entry_row(store: &Store, folder: &str, entry: &DirEntry, cx: &mut App) -> AnyElement {
    let t = cx.theme();
    let (ink, muted, hover) = (t.text, t.muted, t.wash);
    let path = if folder.is_empty() {
        entry.name.clone()
    } else {
        format!("{folder}/{}", entry.name)
    };
    let selector = format!("dock.entry:{path}");
    let (open, menu) = (store.clone(), store.clone());
    let (open_path, menu_path) = (path.clone(), path.clone());
    let dir = entry.dir;
    let icon = if dir { Icon::Folder } else { file_icon(&path) };
    let icon = icon.size(17.0);
    text(14.0)
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(u(11.0))
        .w_full()
        .h(u(ROW))
        .px(u(10.0))
        .rounded(u(9.0))
        .text_color(ink)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(if dir { icon.color(muted) } else { icon })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(entry.name.clone()),
        )
        .when(!dir, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .mono(cx)
                    .text_size(u(11.5))
                    .text_color(muted)
                    .child(size_label(entry.bytes)),
            )
        })
        .on_click(move |_, _, cx| {
            if dir {
                open.browse(open_path.clone(), cx);
            } else {
                open.open_file(&open_path, 0, cx);
            }
        })
        .context_items(move |_, _| file_items(&menu, &menu_path, dir))
        .into_any_element()
}

/// Runs a file action and says so when it worked.
fn act(store: &Store, path: &str, action: FileAction, done: Option<&'static str>, cx: &mut App) {
    let reply = store.file_action(path.to_owned(), action, cx);
    let store = store.clone();
    cx.spawn(async move |cx| {
        if matches!(reply.await, Ok(Ok(())))
            && let Some(done) = done
        {
            cx.update(|cx| store.toast(done, ToastKind::Ok, false, cx));
        }
    })
    .detach();
}

fn reveal_item(store: &Store, path: &str) -> MenuItem {
    let (store, path) = (store.clone(), path.to_owned());
    MenuItem::new("Show in folder", Icon::FolderOpen, move |_, cx| {
        act(&store, &path, FileAction::Reveal, None, cx)
    })
}

/// Copies a picture in the project to the clipboard.
fn copy_picture(store: &Store, path: &str, cx: &mut App) {
    let svg = preview_of(path) == Preview::Svg;
    let session = store.session.read(cx).id.clone();
    let got = picture::fetch(
        store,
        picture::Source::Project {
            session,
            path: path.to_owned(),
        },
        cx,
    );
    let (store, path) = (store.clone(), path.to_owned());
    cx.spawn(async move |cx| {
        let copied = match got.await {
            Err(_) => false,
            Ok(body) if svg => match String::from_utf8(body) {
                Ok(source) => {
                    let copy = cx.update(|cx| media::copy_drawing(source.into(), cx));
                    copy.await.is_ok()
                }
                Err(_) => false,
            },
            Ok(body) => cx.update(|cx| {
                picture::clip(&path, body)
                    .map(|image| cx.write_to_clipboard(ClipboardItem::new_image(&image)))
                    .is_some()
            }),
        };
        cx.update(|cx| {
            let (message, kind) = if copied {
                ("Image copied", ToastKind::Ok)
            } else {
                ("The image could not be copied.", ToastKind::Info)
            };
            store.toast(message, kind, false, cx);
        });
    })
    .detach();
}

fn copy_item(store: &Store, path: &str) -> MenuItem {
    let (store, path) = (store.clone(), path.to_owned());
    MenuItem::new("Copy image", Icon::Copy, move |_, cx| {
        copy_picture(&store, &path, cx)
    })
}

/// The menu of a picture in the project.
fn image_items(store: &Store, path: &str) -> Vec<MenuItem> {
    vec![copy_item(store, path), reveal_item(store, path)]
}

/// The menu of a row of the browser.
fn file_items(store: &Store, path: &str, dir: bool) -> Vec<MenuItem> {
    if dir {
        return vec![reveal_item(store, path)];
    }
    let preview = preview_of(path);
    let mut items = Vec::new();
    if matches!(preview, Preview::Svg | Preview::Image) {
        items.push(copy_item(store, path));
    }
    let (copy, copy_path) = (store.clone(), path.to_owned());
    items.push(MenuItem::new("Copy file", Icon::File, move |_, cx| {
        act(&copy, &copy_path, FileAction::Copy, Some("File copied"), cx)
    }));
    if preview == Preview::Page {
        let (open, open_path) = (store.clone(), path.to_owned());
        items.push(MenuItem::new(
            "Open in browser",
            Icon::Browser,
            move |_, cx| act(&open, &open_path, FileAction::Open, None, cx),
        ));
    }
    items.push(reveal_item(store, path));
    items
}

impl Render for FilesPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strip = self.tab_strip(cx).into_any_element();
        let rest = self.file(cx);
        section(cx).child(strip).children(rest)
    }
}
