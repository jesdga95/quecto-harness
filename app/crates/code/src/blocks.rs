//! The blocks: each a box around a [`Pane`] with its own scrolling.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Point, RenderOnce, ScrollHandle, SharedString, Stateful,
    Window, div, point, px,
};
use theme::{ActiveTheme as _, FontExt as _, u};
use ui::{CopyButton, scrollbar};

use crate::doc::{Doc, Kind, Row};
use crate::memory::{Memory, cached};
use crate::pane::{CutLook, Gutter, HunkActions, Look, Pane};
use crate::select::selectable;

/// A scroll handle that lives as long as the element of this id is drawn.
fn scroll_handle(id: &ElementId, window: &mut Window, cx: &mut App) -> ScrollHandle {
    window
        .use_keyed_state(
            ElementId::NamedChild(id.clone().into(), "scroll".into()),
            cx,
            |_, _| ScrollHandle::new(),
        )
        .read(cx)
        .clone()
}

fn child(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

/// Keeps a wheel turn that moved an inner box from also moving what holds it.
/// Wraps the element that tracks `handle`.
pub fn chain_scroll(
    wrapper: Div,
    id: &ElementId,
    handle: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let last = window.use_keyed_state(child(id, "chain"), cx, |_, _| Point::default());
    let handle = handle.clone();
    wrapper.on_scroll(move |_, _, cx| {
        let now = handle.offset();
        if *last.read(cx) != now {
            last.update(cx, |last, _| *last = now);
            cx.stop_propagation();
        }
    })
}

/// A box that scrolls sideways only, leaving a vertical wheel to its parents.
fn sideways(id: ElementId, handle: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(handle)
}

/// The box of `height` at most that scrolls both ways, with its bars.
fn clamped(id: &ElementId, height: f32, pane: Pane, window: &mut Window, cx: &mut App) -> Div {
    let handle = scroll_handle(id, window, cx);
    let scope = pane.scope();
    let scroller = div()
        .id(child(id, "box"))
        .flex()
        .flex_col()
        .max_h(u(height))
        .overflow_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(&handle)
        .child(pane);
    let wrapper = div()
        .relative()
        .flex()
        .flex_col()
        .child(selectable(scope, scroller).scrolls())
        .child(scrollbar(&handle, false, cx))
        .child(scrollbar(&handle, true, cx));
    chain_scroll(wrapper, id, &handle, window, cx)
}

/// One unified patch. The track is as wide as the longest line.
#[derive(IntoElement)]
pub struct DiffBlock {
    id: ElementId,
    doc: Arc<Doc>,
    flat: bool,
    actions: Option<HunkActions>,
}

impl DiffBlock {
    /// `doc` is from [`Doc::diff`].
    pub fn new(id: impl Into<ElementId>, doc: Arc<Doc>) -> DiffBlock {
        DiffBlock {
            id: id.into(),
            doc,
            flat: false,
            actions: None,
        }
    }

    /// Square and on the page's surface, as under a file row.
    pub fn flat(mut self) -> DiffBlock {
        self.flat = true;
        self
    }

    /// Buttons for one hunk, shown on its header while it is hovered.
    pub fn actions(
        mut self,
        f: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> DiffBlock {
        self.actions = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for DiffBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let mut look = Look::new(11.5, 11.5 * 1.65, t.text_2);
        look.gutter = Gutter::Diff;
        look.pad = [0.0, 12.0, 0.0, 0.0];
        if !self.flat {
            look.pad = [6.0, 12.0, 6.0, 0.0];
        }
        look.foot = (62.0, 6.0, 2.0, 11.0);
        let (page, surface, hair) = (t.page, t.surface, t.hair);
        let handle = scroll_handle(&self.id, window, cx);
        let pane = Pane::new(child(&self.id, "lines"), self.doc, look).actions(self.actions);
        let bar = scrollbar(&handle, true, cx);
        let scope = pane.scope();
        div()
            .relative()
            .flex()
            .flex_col()
            .map(|d| {
                if self.flat {
                    d.bg(page)
                } else {
                    d.bg(surface)
                        .border(u(1.0))
                        .border_color(hair)
                        .rounded(u(10.0))
                }
            })
            .child(selectable(scope, sideways(self.id, &handle).child(pane)))
            .child(bar)
    }
}

/// A file as read: numbers that hold still, the code beside them.
#[derive(IntoElement)]
pub struct FileBlock {
    id: ElementId,
    doc: Arc<Doc>,
}

impl FileBlock {
    /// `doc` is from [`Doc::read`].
    pub fn new(id: impl Into<ElementId>, doc: Arc<Doc>) -> FileBlock {
        FileBlock { id: id.into(), doc }
    }
}

impl RenderOnce for FileBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let mut look = Look::new(11.5, 11.5 * 1.6, t.text_2);
        look.gutter = Gutter::Numbers {
            left: 12.0,
            right: 10.0,
            bg: t.surface_2,
        };
        look.pad = [10.0, 13.0, 10.0, 13.0];
        look.pad_before_foot = true;
        look.foot = (13.0, 6.0, 9.0, 11.0);
        let (surface, hair) = (t.surface_2, t.hair);
        let pane = Pane::new(child(&self.id, "lines"), self.doc, look);
        // The border is inside the 340px the box may take.
        clamped(&self.id, 338.0, pane, window, cx)
            .bg(surface)
            .border(u(1.0))
            .border_color(hair)
            .rounded(u(12.0))
    }
}

/// A whole file filling its parent, with numbers that hold still and the line
/// a link named.
#[derive(IntoElement)]
pub struct SourceView {
    id: ElementId,
    doc: Arc<Doc>,
    mark: i64,
    follow: bool,
    handle: Option<ScrollHandle>,
}

impl SourceView {
    /// `doc` is from [`Doc::source`].
    pub fn new(id: impl Into<ElementId>, doc: Arc<Doc>) -> SourceView {
        SourceView {
            id: id.into(),
            doc,
            mark: 0,
            follow: false,
            handle: None,
        }
    }

    /// Marks a line, counted from one, and brings it to the middle. Zero marks
    /// nothing; a line the file lacks marks its last.
    pub fn mark(mut self, line: i64) -> SourceView {
        self.mark = line;
        self
    }

    /// Stays at the end while the file is still being written.
    pub fn follow(mut self, follow: bool) -> SourceView {
        self.follow = follow;
        self
    }

    /// For an owner that reads or sets the position.
    pub fn handle(mut self, handle: &ScrollHandle) -> SourceView {
        self.handle = Some(handle.clone());
        self
    }
}

impl RenderOnce for SourceView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const LINE: f32 = 12.5 * 1.55;
        const PAD: f32 = 14.0;
        let t = cx.theme();
        let zoom = t.zoom();
        let mut look = Look::new(12.5, LINE, t.text_2);
        look.gutter = Gutter::Numbers {
            left: PAD,
            right: 10.0,
            bg: t.surface_2,
        };
        look.pad = [PAD, 16.0, PAD, 16.0];
        let count = self.doc.rows().len();
        look.mark = (self.mark > 0).then(|| (self.mark as usize).min(count).saturating_sub(1));
        let surface = t.surface_2;
        let handle = self
            .handle
            .unwrap_or_else(|| scroll_handle(&self.id, window, cx));

        // The mark is brought into view once, when it or the file changes.
        let seen = window.use_keyed_state(child(&self.id, "seen"), cx, |_, _| (0, usize::MAX));
        let now = (self.doc.id(), look.mark.unwrap_or(usize::MAX));
        let height = f32::from(handle.bounds().size.height) / zoom;
        if let Some(line) = look.mark
            && *seen.read(cx) != now
        {
            if height > 0.0 {
                let top = PAD + line as f32 * LINE;
                let y = (top - (height / 2.0).round()).max(0.0);
                handle.set_offset(point(handle.offset().x, px(-y * zoom)));
                seen.update(cx, |seen, _| *seen = now);
            } else {
                window.request_animation_frame();
            }
        } else if self.follow {
            handle.scroll_to_bottom();
        }

        let pane = Pane::new(child(&self.id, "lines"), self.doc, look);
        scrolled(self.id, &handle, pane, cx).bg(surface)
    }
}

/// Text in the code face, wrapped, in a box that scrolls past 320px.
#[derive(IntoElement)]
pub struct MonoBlock {
    id: ElementId,
    text: SharedString,
}

fn fingerprint(parts: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn key(id: &ElementId) -> SharedString {
    format!("{id}").into()
}

impl MonoBlock {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> MonoBlock {
        MonoBlock {
            id: id.into(),
            text: text.into(),
        }
    }
}

impl RenderOnce for MonoBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let mut look = Look::new(12.0, 12.0 * 1.55, t.text_2);
        look.pad = [11.0, 13.0, 11.0, 13.0];
        look.wrap = true;
        let surface = t.surface_2;
        let text = self.text;
        let doc = cached(key(&self.id), fingerprint(&text), cx, || Doc::plain(&text));
        let pane = Pane::new(child(&self.id, "lines"), doc, look);
        clamped(&self.id, 320.0, pane, window, cx)
            .bg(surface)
            .rounded(u(12.0))
    }
}

/// One command drawn as the console it ran in.
#[derive(IntoElement)]
pub struct TerminalCard {
    id: ElementId,
    command: SharedString,
    output: SharedString,
    exit: Option<i64>,
    truncated: bool,
    limit_bytes: i64,
}

/// How many lines of output show until the rest is asked for.
const CLAMP: usize = 14;

impl TerminalCard {
    pub fn new(
        id: impl Into<ElementId>,
        command: impl Into<SharedString>,
        output: impl Into<SharedString>,
        exit: Option<i64>,
    ) -> TerminalCard {
        TerminalCard {
            id: id.into(),
            command: command.into(),
            output: output.into(),
            exit,
            truncated: false,
            limit_bytes: 16384,
        }
    }

    pub fn truncated(mut self, truncated: bool, limit_bytes: i64) -> TerminalCard {
        self.truncated = truncated;
        self.limit_bytes = limit_bytes;
        self
    }
}

impl RenderOnce for TerminalCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ink = if self.exit.is_some_and(|c| c != 0) {
            t.term_bad
        } else {
            t.term_ink
        };
        let mut look = Look::new(12.0, 12.0 * 1.7, ink);
        look.pad = [12.0, 14.0, 12.0, 14.0];
        let (bg, muted, bright, prompt) = (t.term_bg, t.term_muted, t.term_ink, t.term_prompt);

        let id_key = key(&self.id);
        let whole = Memory::is_open(&id_key, cx);
        let held = if self.output.trim().is_empty() {
            0
        } else {
            self.output.trim_end().split('\n').count()
        };
        let more = held > CLAMP;
        let commands = if self.command.is_empty() {
            0
        } else {
            self.command.split('\n').count()
        };
        look.prompt = (commands, prompt);
        let print = fingerprint(&(&self.command, &self.output, whole));
        let (command, output) = (self.command, self.output);
        let doc = cached(id_key.clone(), print, cx, || {
            let mut rows = Vec::new();
            if !command.is_empty() {
                let said = format!("$ {command}");
                rows.extend(said.split('\n').map(|l| Row::new(Kind::Line, None, l)));
            }
            if held > 0 {
                let shown = if whole { held } else { held.min(CLAMP) };
                rows.extend(
                    output
                        .trim_end()
                        .split('\n')
                        .take(shown)
                        .map(|l| Row::new(Kind::Line, None, l.strip_suffix('\r').unwrap_or(l))),
                );
            }
            Doc::from_rows(rows)
        });

        let mut footer = Vec::new();
        if let Some(code) = self.exit {
            footer.push(format!("Exit {code}"));
        }
        if self.truncated {
            let kb = (self.limit_bytes as f64 / 1024.0).round();
            footer.push(format!("Truncated to {kb} kb, head and tail kept"));
        }
        if more {
            footer.push(if whole {
                "Show less".into()
            } else {
                format!("{} more lines", held - CLAMP)
            });
        }
        let footer = footer.join(" \u{b7} ");

        let handle = scroll_handle(&self.id, window, cx);
        let pane = Pane::new(child(&self.id, "lines"), doc, look);
        let bar = scrollbar(&handle, true, cx);
        let scope = pane.scope();
        div()
            .flex()
            .flex_col()
            .rounded(u(12.0))
            .bg(bg)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(selectable(
                        scope,
                        sideways(child(&self.id, "scroll-x"), &handle).child(pane),
                    ))
                    .child(bar),
            )
            .when(!footer.is_empty(), |d| {
                let foot = div()
                    .id(child(&self.id, "foot"))
                    .px(u(14.0))
                    .pb(u(11.0))
                    .mono(cx)
                    .text_size(u(11.5))
                    .line_height(u(17.25))
                    .text_color(muted)
                    .child(footer);
                d.child(if more {
                    foot.cursor_pointer()
                        .hover(|s| s.text_color(bright))
                        .on_click(move |_, window, cx| {
                            Memory::set_open(id_key.clone(), !whole, cx);
                            window.refresh();
                        })
                } else {
                    foot
                })
            })
    }
}

/// A terminal log filling its parent, which draws the dark box behind it.
#[derive(IntoElement)]
pub struct LogView {
    id: ElementId,
    doc: Arc<Doc>,
    follow: bool,
    handle: Option<ScrollHandle>,
    on_fold: Option<Open>,
}

impl LogView {
    /// `doc` is from [`Doc::from_rows`]; a row's kind gives its ink.
    pub fn new(id: impl Into<ElementId>, doc: Arc<Doc>) -> LogView {
        LogView {
            id: id.into(),
            doc,
            follow: false,
            handle: None,
            on_fold: None,
        }
    }

    /// What a click on a [`Kind::Fold`] row does.
    pub fn on_fold(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> LogView {
        self.on_fold = Some(Rc::new(f));
        self
    }

    /// Stays at the end while output arrives.
    pub fn follow(mut self, follow: bool) -> LogView {
        self.follow = follow;
        self
    }

    pub fn handle(mut self, handle: &ScrollHandle) -> LogView {
        self.handle = Some(handle.clone());
        self
    }
}

impl RenderOnce for LogView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let mut look = Look::new(12.0, 12.0 * 1.7, t.term_ink);
        look.pad = [12.0, 14.0, 12.0, 14.0];
        look.cut = Some(CutLook {
            ink: t.term_muted,
            link: t.term_prompt,
            rule: t.term_edge,
        });
        let handle = self
            .handle
            .unwrap_or_else(|| scroll_handle(&self.id, window, cx));
        if self.follow {
            handle.scroll_to_bottom();
        }
        let pane = Pane::new(child(&self.id, "lines"), self.doc, look).on_fold(self.on_fold);
        scrolled(self.id, &handle, pane, cx)
    }
}

type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// A pane that fills its box and scrolls both ways, with its selection and bars.
fn scrolled(id: ElementId, handle: &ScrollHandle, pane: Pane, cx: &App) -> Div {
    let scope = pane.scope();
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_h(px(0.0))
        .child(
            selectable(
                scope,
                div()
                    .id(id)
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(handle)
                    .child(pane),
            )
            .scrolls(),
        )
        .child(scrollbar(handle, false, cx))
        .child(scrollbar(handle, true, cx))
}

/// What one write or edit put in its file: the path, the lines with a long
/// middle folded, and the counts.
#[derive(IntoElement)]
pub struct WriteDiff {
    id: ElementId,
    path: SharedString,
    removed: SharedString,
    added: SharedString,
    counts: (i64, i64),
    on_open: Option<Open>,
}

/// The lines kept at each end of a folded write.
const HEAD: usize = 3;
const TAIL: usize = 4;

impl WriteDiff {
    /// `counts` are the lines added and removed.
    pub fn new(
        id: impl Into<ElementId>,
        path: impl Into<SharedString>,
        removed: impl Into<SharedString>,
        added: impl Into<SharedString>,
        counts: (i64, i64),
    ) -> WriteDiff {
        WriteDiff {
            id: id.into(),
            path: path.into(),
            removed: removed.into(),
            added: added.into(),
            counts,
            on_open: None,
        }
    }

    /// What a click on the path does.
    pub fn on_open(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> WriteDiff {
        self.on_open = Some(Rc::new(f));
        self
    }
}

fn written<'a>(text: &'a str, kind: Kind) -> impl Iterator<Item = Row> + 'a {
    let lines = (!text.is_empty()).then(|| text.strip_suffix('\n').unwrap_or(text));
    lines
        .into_iter()
        .flat_map(|t| t.split('\n'))
        .map(move |l| Row::new(kind, None, l.strip_suffix('\r').unwrap_or(l)))
}

impl RenderOnce for WriteDiff {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let mut look = Look::new(12.0, 12.0 * 1.6, t.text);
        look.gutter = Gutter::Sign;
        look.pad = [2.0, 13.0, 2.0, 13.0];
        let (surface, ink, mode, muted, ok, crit) =
            (t.surface_2, t.text, t.mode, t.muted, t.ok, t.crit);

        let id_key = key(&self.id);
        let whole = Memory::is_open(&id_key, cx);
        let (removed, added) = (self.removed.clone(), self.added.clone());
        let print = fingerprint(&(&removed, &added, whole));
        let doc = cached(id_key.clone(), print, cx, || {
            let mut rows: Vec<Row> = written(&removed, Kind::Removed)
                .chain(written(&added, Kind::Added))
                .collect();
            if !whole && rows.len() > HEAD + TAIL + 1 {
                let hidden = rows.len() - HEAD - TAIL;
                let fold = Row::new(Kind::Fold, None, format!("\u{2026} {hidden} more lines"));
                rows.splice(HEAD..HEAD + hidden, [fold]);
            }
            Doc::from_rows(rows)
        });
        let pane = Pane::new(child(&self.id, "lines"), doc, look).on_fold(Some(Rc::new(
            move |window: &mut Window, cx: &mut App| {
                Memory::set_open(id_key.clone(), true, cx);
                window.refresh();
            },
        )));
        let body = clamped(&self.id, 360.0, pane, window, cx);

        let on_open = self.on_open;
        let head = div()
            .flex()
            .items_center()
            .gap(u(8.0))
            .pt(u(6.0))
            .pr(u(6.0))
            .pb(u(2.0))
            .pl(u(13.0))
            .child(
                div().flex_1().min_w_0().child(
                    div()
                        .id(child(&self.id, "path"))
                        .medium()
                        .mono(cx)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(ink)
                        .child(self.path)
                        .when_some(on_open, |d, f| {
                            d.cursor_pointer()
                                .hover(|s| s.text_color(mode))
                                .on_click(move |_, window, cx| f(window, cx))
                        }),
                ),
            )
            .child(CopyButton::new(
                child(&self.id, "copy"),
                self.added,
                "Copy the new text",
            ));
        let stat = |color, text: String| div().text_color(color).child(text);
        let foot = div()
            .flex()
            .gap(u(7.2))
            .px(u(13.0))
            .pt(u(6.0))
            .pb(u(9.0))
            .child("\u{2514}")
            .child(stat(ok, format!("+{}", self.counts.0)))
            .child(stat(crit, format!("\u{2212}{}", self.counts.1)))
            .child("\u{b7} 1 file");
        div()
            .flex()
            .flex_col()
            .rounded(u(12.0))
            .bg(surface)
            .mono(cx)
            .text_size(u(12.0))
            .line_height(u(19.2))
            .text_color(muted)
            .child(head)
            .child(body)
            .child(foot)
    }
}
